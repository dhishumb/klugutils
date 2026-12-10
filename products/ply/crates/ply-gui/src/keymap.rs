//! Key bindings: chords → actions, with optional zellij-style key modes.
//!
//! Two shapes coexist:
//!
//! * **Direct chords** (`cmd+d`, `ctrl+shift+p`) run their actions from
//!   normal terminal input. This is ply's own default.
//! * **Key modes** (`ctrl+p` → "pane" mode, then `d` splits down): a
//!   chord switches the mode, plain keys inside the mode run actions, and
//!   `Mode("normal")` leaves. While a mode is active unbound keys are
//!   swallowed, except in a *passthrough* mode ("locked"), where every key
//!   goes to the terminal until the unlock chord.
//!
//! Presets: `ply` (the ⌘ chords) and `zellij` (zellij's default modes on
//! top of the ⌘ chords). `[keys]` in config.toml picks a preset and adds
//! or overrides bindings.

use std::collections::HashMap;

use ply_palette::Action;
use winit::event::KeyEvent;
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyName {
    Char(char),
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    F(u8),
}

/// How `spell` names the `cmd` modifier: the key it is on this platform.
/// Off macOS `cmd` is the Super key, and "Command+:" named a key the
/// keyboard doesn't have (the locked band, the sidebar's foot).
pub const CMD_WORD: &str = if cfg!(target_os = "macos") {
    "Command+"
} else {
    "Super+"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub key: KeyName,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

impl KeyChord {
    /// Parse `"ctrl+shift+d"`, `"cmd+["`, `"alt+left"`, `"1"`, `"?"`.
    /// Letters are case-folded (`"D"` is `shift+d`); punctuation ignores
    /// shift, since `?` already implies it on most layouts.
    pub fn parse(s: &str) -> Option<Self> {
        let mut chord = KeyChord {
            key: KeyName::Escape,
            ctrl: false,
            alt: false,
            shift: false,
            cmd: false,
        };
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        // Allow a trailing "+" key ("ctrl++") by splitting on '+' but
        // treating an empty final segment as the '+' key itself.
        let mut parts: Vec<&str> = s.split('+').collect();
        let mut key_str = parts.pop()?.trim().to_string();
        if key_str.is_empty() {
            key_str = "+".into();
            // "ctrl++" splits into ["ctrl", "", ""]: drop one more empty.
            if parts.last().map(|p| p.is_empty()).unwrap_or(false) {
                parts.pop();
            }
        }
        for m in parts {
            match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "c" => chord.ctrl = true,
                "alt" | "opt" | "option" | "meta" => chord.alt = true,
                "shift" | "s" => chord.shift = true,
                "cmd" | "super" | "command" | "win" => chord.cmd = true,
                _ => return None,
            }
        }
        let lower = key_str.to_ascii_lowercase();
        chord.key = match lower.as_str() {
            "enter" | "return" | "cr" => KeyName::Enter,
            "tab" => KeyName::Tab,
            "esc" | "escape" => KeyName::Escape,
            "space" => KeyName::Space,
            "backspace" | "bs" => KeyName::Backspace,
            "up" | "arrowup" => KeyName::Up,
            "down" | "arrowdown" => KeyName::Down,
            "left" | "arrowleft" => KeyName::Left,
            "right" | "arrowright" => KeyName::Right,
            "pageup" | "pgup" => KeyName::PageUp,
            "pagedown" | "pgdn" | "pgdown" => KeyName::PageDown,
            "home" => KeyName::Home,
            "end" => KeyName::End,
            f if f.starts_with('f') && f[1..].parse::<u8>().is_ok() => {
                KeyName::F(f[1..].parse().ok()?)
            }
            _ => {
                let mut chars = key_str.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                if c.is_alphabetic() {
                    if c.is_uppercase() {
                        chord.shift = true;
                    }
                    KeyName::Char(c.to_lowercase().next().unwrap_or(c))
                } else {
                    chord.shift = false;
                    KeyName::Char(c)
                }
            }
        };
        Some(chord)
    }

    /// The chord for a winit key event. `None` for bare modifier presses
    /// and keys we don't model.
    pub fn from_event(event: &KeyEvent, mods: ModifiersState) -> Option<Self> {
        let ctrl = mods.control_key();
        let alt = mods.alt_key();
        let shift = mods.shift_key();
        let cmd = mods.super_key();
        // With Alt/Cmd/Ctrl held, macOS reports the layout-translated
        // character (Option+a = "å"); bindings want the bare key.
        let logical = if alt || cmd || ctrl {
            event.key_without_modifiers()
        } else {
            event.logical_key.clone()
        };
        let (key, shift) = match logical {
            WKey::Named(n) => (
                match n {
                    NamedKey::Enter => KeyName::Enter,
                    NamedKey::Tab => KeyName::Tab,
                    NamedKey::Escape => KeyName::Escape,
                    NamedKey::Space => KeyName::Space,
                    NamedKey::Backspace => KeyName::Backspace,
                    NamedKey::ArrowUp => KeyName::Up,
                    NamedKey::ArrowDown => KeyName::Down,
                    NamedKey::ArrowLeft => KeyName::Left,
                    NamedKey::ArrowRight => KeyName::Right,
                    NamedKey::PageUp => KeyName::PageUp,
                    NamedKey::PageDown => KeyName::PageDown,
                    NamedKey::Home => KeyName::Home,
                    NamedKey::End => KeyName::End,
                    NamedKey::F1 => KeyName::F(1),
                    NamedKey::F2 => KeyName::F(2),
                    NamedKey::F3 => KeyName::F(3),
                    NamedKey::F4 => KeyName::F(4),
                    NamedKey::F5 => KeyName::F(5),
                    NamedKey::F6 => KeyName::F(6),
                    NamedKey::F7 => KeyName::F(7),
                    NamedKey::F8 => KeyName::F(8),
                    NamedKey::F9 => KeyName::F(9),
                    NamedKey::F10 => KeyName::F(10),
                    NamedKey::F11 => KeyName::F(11),
                    NamedKey::F12 => KeyName::F(12),
                    _ => return None,
                },
                shift,
            ),
            WKey::Character(s) => {
                let c = s.chars().next()?;
                if c == ' ' {
                    (KeyName::Space, shift)
                } else if c.is_alphabetic() {
                    (KeyName::Char(c.to_lowercase().next().unwrap_or(c)), shift)
                } else {
                    // `?`, `[`, `+`: the character already encodes shift.
                    (KeyName::Char(c), false)
                }
            }
            _ => return None,
        };
        Some(KeyChord {
            key,
            ctrl,
            alt,
            shift,
            cmd,
        })
    }

    /// Spelled out for prose and the sidebar's foot, no glyphs: `x`,
    /// `H` (a shifted letter is its capital), `Backspace`, `Command+t`
    /// (`Super+t` off macOS: `CMD_WORD`).
    pub fn spell(&self) -> String {
        let mut s = String::new();
        if self.cmd {
            s.push_str(CMD_WORD);
        }
        if self.ctrl {
            s.push_str("Control+");
        }
        if self.alt {
            s.push_str("Option+");
        }
        let k = match self.key {
            KeyName::Char(c) if self.shift => return format!("{s}{}", c.to_uppercase()),
            KeyName::Char(c) => c.to_string(),
            KeyName::Enter => "Enter".into(),
            KeyName::Tab => "Tab".into(),
            KeyName::Escape => "Esc".into(),
            KeyName::Space => "Space".into(),
            KeyName::Backspace => "Backspace".into(),
            KeyName::Up => "Up".into(),
            KeyName::Down => "Down".into(),
            KeyName::Left => "Left".into(),
            KeyName::Right => "Right".into(),
            KeyName::PageUp => "Page Up".into(),
            KeyName::PageDown => "Page Down".into(),
            KeyName::Home => "Home".into(),
            KeyName::End => "End".into(),
            KeyName::F(n) => format!("F{n}"),
        };
        if self.shift {
            s.push_str("Shift+");
        }
        s.push_str(&k);
        s
    }

    /// Spelled the way keymap files spell it: `cmd+d`, `cmd+shift+p`,
    /// `ctrl+cmd+f`, `H` (a shifted letter alone is its capital), `left`.
    /// The help's key column: `klug_help` folds these (`cmd+h/j/k/l`) and
    /// reads them back, so a test can find every binding in the help.
    pub fn name(&self) -> String {
        let key = match self.key {
            KeyName::Char(c) if self.shift && !(self.ctrl || self.alt || self.cmd) => {
                return c.to_uppercase().to_string();
            }
            KeyName::Char(c) => c.to_string(),
            KeyName::Enter => "enter".into(),
            KeyName::Tab => "tab".into(),
            KeyName::Escape => "esc".into(),
            KeyName::Space => "space".into(),
            KeyName::Backspace => "backspace".into(),
            KeyName::Up => "up".into(),
            KeyName::Down => "down".into(),
            KeyName::Left => "left".into(),
            KeyName::Right => "right".into(),
            KeyName::PageUp => "pageup".into(),
            KeyName::PageDown => "pagedown".into(),
            KeyName::Home => "home".into(),
            KeyName::End => "end".into(),
            KeyName::F(n) => format!("f{n}"),
        };
        let mut s = String::new();
        for (on, m) in [
            (self.ctrl, "ctrl+"),
            (self.alt, "alt+"),
            (self.cmd, "cmd+"),
            (self.shift, "shift+"),
        ] {
            if on {
                s.push_str(m);
            }
        }
        s + &key
    }

    /// Compact display for the which-key sheet and help: `⌘⇧D`, `Ctrl+G`, `Alt+←`.
    pub fn display(&self) -> String {
        let mut s = String::new();
        if self.cmd {
            s.push('⌘');
        }
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        if self.shift {
            s.push('⇧');
        }
        let k = match self.key {
            KeyName::Char(c) => c.to_uppercase().to_string(),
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
        };
        s.push_str(&k);
        s
    }
}

#[derive(Debug, Default, Clone)]
pub struct ModeMap {
    binds: HashMap<KeyChord, Vec<Action>>,
    /// Insertion order, for stable help listings.
    order: Vec<KeyChord>,
    /// Unbound keys go to the terminal (zellij's "locked").
    pub passthrough: bool,
}

impl ModeMap {
    fn bind(&mut self, chord: KeyChord, actions: Vec<Action>) {
        if !self.binds.contains_key(&chord) {
            self.order.push(chord);
        }
        self.binds.insert(chord, actions);
    }
}

#[derive(Debug, Default, Clone)]
pub struct Keymap {
    direct: ModeMap,
    modes: HashMap<String, ModeMap>,
    /// Mode names in definition order (hints, help).
    mode_order: Vec<String>,
}

impl Keymap {
    pub fn preset(name: &str) -> Keymap {
        load_preset(name)
    }

    /// Build from config: preset + overrides. Bad chords or action names
    /// are logged and skipped so a typo never locks the user out.
    pub fn from_config(keys: &ply_config::Keys) -> Keymap {
        let mut km = Keymap::preset(&keys.preset);
        for (chord, actions) in &keys.direct {
            km.bind_str(None, chord, actions);
        }
        for (mode, binds) in &keys.modes {
            for (chord, actions) in binds {
                km.bind_str(Some(mode), chord, actions);
            }
        }
        km
    }

    fn bind_str(&mut self, mode: Option<&str>, chord: &str, actions: &[String]) {
        let Some(c) = KeyChord::parse(chord) else {
            tracing::warn!(chord, "keys: unparseable chord, skipped");
            return;
        };
        let mut acts = Vec::new();
        for a in actions {
            match ply_palette::parse(a) {
                Ok(action) => acts.push(action),
                Err(e) => {
                    tracing::warn!(chord, action = %a, error = %e, "keys: unknown action, skipped");
                    return;
                }
            }
        }
        self.bind(mode, c, acts);
    }

    fn bind(&mut self, mode: Option<&str>, chord: KeyChord, actions: Vec<Action>) {
        match mode {
            None => self.direct.bind(chord, actions),
            Some(m) => {
                if !self.modes.contains_key(m) {
                    self.mode_order.push(m.to_string());
                }
                self.modes
                    .entry(m.to_string())
                    .or_default()
                    .bind(chord, actions)
            }
        }
    }

    fn set_passthrough(&mut self, mode: &str) {
        if !self.modes.contains_key(mode) {
            self.mode_order.push(mode.to_string());
        }
        self.modes.entry(mode.to_string()).or_default().passthrough = true;
    }

    pub fn has_mode(&self, mode: &str) -> bool {
        self.modes.contains_key(mode)
    }

    pub fn is_passthrough(&self, mode: &str) -> bool {
        self.modes.get(mode).map(|m| m.passthrough).unwrap_or(false)
    }

    /// A mode you stay in until Esc: some key in it acts and leaves you
    /// there (resize, move, zellij's pane), or it passes keys through
    /// (locked). A ⌘ group isn't one — every key ends in `normal` or
    /// another mode.
    pub fn is_sticky(&self, mode: &str) -> bool {
        self.modes.get(mode).is_some_and(|m| {
            m.passthrough
                || m.binds
                    .values()
                    .any(|acts| !matches!(acts.last(), Some(Action::Mode(_))))
        })
    }

    /// Actions for a chord in the given key mode (`None` = normal).
    pub fn lookup(&self, mode: Option<&str>, chord: &KeyChord) -> Option<&[Action]> {
        let map = match mode {
            None => &self.direct,
            Some(m) => self.modes.get(m)?,
        };
        map.binds.get(chord).map(|v| v.as_slice())
    }

    /// The first key in `mode` that does `want` (and at most leaves the
    /// mode after it), spelled out: the sidebar's foot names the keys
    /// the group really has, rebound ones included.
    pub fn key_for(&self, mode: Option<&str>, want: impl Fn(&Action) -> bool) -> Option<String> {
        let map = match mode {
            None => &self.direct,
            Some(m) => self.modes.get(m)?,
        };
        map.order
            .iter()
            .find(|c| {
                let acts: Vec<&Action> = map
                    .binds
                    .get(c)
                    .into_iter()
                    .flatten()
                    .filter(|a| {
                        !matches!(a, Action::Mode(m) if m == "normal" || Some(m.as_str()) == mode)
                    })
                    .collect();
                matches!(acts.as_slice(), [a] if want(a))
            })
            .map(|c| c.spell())
    }

    /// Every binding of one level (`None` = the direct chords), in
    /// definition order: what the help (`crate::help`) is built from.
    pub fn bindings(&self, mode: Option<&str>) -> Vec<(KeyChord, &[Action])> {
        let map = match mode {
            None => &self.direct,
            Some(m) => match self.modes.get(m) {
                Some(mm) => mm,
                None => return Vec::new(),
            },
        };
        map.order
            .iter()
            .filter_map(|c| map.binds.get(c).map(|a| (*c, a.as_slice())))
            .collect()
    }

    /// The key modes, in definition order.
    pub fn mode_names(&self) -> &[String] {
        &self.mode_order
    }

    /// The which-key panel for one level: what a key does from here,
    /// alphabetised the way doom's popup is. `None` is the top level,
    /// shown while ⌘ is held with nothing else pressed, so ⌘ is dropped
    /// from those chords — the panel says `d`, not `⌘d`, because the ⌘
    /// is already under your finger. A key that opens another level is
    /// a prefix and reads `+panes`, doom's spelling.
    pub fn which_key(&self, mode: Option<&str>) -> Vec<WhichKeyEntry> {
        let mut out = self.entries(mode, mode.is_none(), true);
        out.sort_by_cached_key(|e| sort_key(&e.key));
        out
    }

    /// The chords that lead to `mode`, shallowest first: `["⌘p"]` for
    /// panes, `["⌘p", "R"]` for the resize mode entered from it. Empty
    /// when nothing binds it (a mode the user typed into the palette).
    pub fn mode_path(&self, mode: &str) -> Vec<String> {
        fn enters<'a>(map: &'a ModeMap, target: &str) -> Option<&'a KeyChord> {
            map.order.iter().find(|c| {
                map.binds
                    .get(c)
                    .map(|a| {
                        a.iter()
                            .any(|x| matches!(x, Action::Mode(n) if n == target))
                    })
                    .unwrap_or(false)
            })
        }
        if let Some(c) = enters(&self.direct, mode) {
            return vec![c.display()];
        }
        for parent in &self.mode_order {
            if let Some(mm) = self.modes.get(parent)
                && let Some(c) = enters(mm, mode)
                && let Some(p) = enters(&self.direct, parent)
            {
                return vec![p.display(), c.display()];
            }
        }
        Vec::new()
    }

    /// The walk behind `which_key`: one entry per
    /// distinct action, in definition order. `strip_cmd` drops ⌘ from
    /// the displayed chord; `plus_prefix` spells a mode switch `+panes`
    /// instead of `panes mode`.
    fn entries(
        &self,
        mode: Option<&str>,
        strip_cmd: bool,
        plus_prefix: bool,
    ) -> Vec<WhichKeyEntry> {
        let map = match mode {
            None => &self.direct,
            Some(m) => match self.modes.get(m) {
                Some(mm) => mm,
                None => return Vec::new(),
            },
        };
        let show = |c: &KeyChord| {
            if strip_cmd && c.cmd {
                KeyChord { cmd: false, ..*c }.display()
            } else {
                c.display()
            }
        };
        let mut out: Vec<WhichKeyEntry> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut tab_chip: Option<usize> = None;
        let mut tab_first = String::new();
        for chord in &map.order {
            let Some(actions) = map.binds.get(chord) else {
                continue;
            };
            let shown: Vec<&Action> = actions
                .iter()
                .filter(
                    |a| !matches!(a, Action::Mode(m) if m == "normal" || Some(m.as_str()) == mode),
                )
                .collect();
            if shown.is_empty() {
                continue;
            }
            // Only a bare mode switch is a prefix; "split + mode" is a
            // command that happens to land somewhere.
            let prefix = match shown.as_slice() {
                [Action::Mode(m)] => Some(m.as_str()),
                _ => None,
            };
            let label = match prefix {
                Some(m) if plus_prefix => format!("+{m}"),
                _ => shown
                    .iter()
                    .map(|a| a.label())
                    .collect::<Vec<_>>()
                    .join(" + "),
            };
            let prefix = prefix.is_some();
            // `tab 1` … `tab 9` fold into one "⌘1-9 / tab 1-9" chip
            // instead of nine that say the same thing.
            if let Some(Action::GoToTab(n)) = actions.first() {
                match tab_chip {
                    Some(i) => {
                        let e = &mut out[i];
                        e.key = format!("{}-{n}", tab_first);
                        e.desc = format!("tab 1-{n}");
                    }
                    None => {
                        tab_first = show(chord);
                        tab_chip = Some(out.len());
                        out.push(WhichKeyEntry {
                            key: tab_first.clone(),
                            desc: label,
                            prefix: false,
                        });
                    }
                }
                continue;
            }
            // Collapse aliases (cmd+p / cmd+t → "open file") to one chip.
            if seen.contains(&label) {
                continue;
            }
            seen.push(label.clone());
            out.push(WhichKeyEntry {
                key: show(chord),
                desc: label,
                prefix,
            });
        }
        out
    }
}

/// One row of the which-key panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhichKeyEntry {
    pub key: String,
    pub desc: String,
    /// Pressing it opens another level instead of doing something.
    pub prefix: bool,
}

/// doom's `which-key-key-order-alpha`, lowercase first: plain keys
/// (`a` `B` `[` `1-9`) by letter, then named keys (`Space`, `←`), then
/// chords that still carry a modifier (`Ctrl+P` in the zellij preset).
fn sort_key(key: &str) -> (u8, String, bool) {
    let modified = key.starts_with('⌘') || key.starts_with("Ctrl+") || key.starts_with("Alt+");
    let bare = key.strip_prefix('⇧').unwrap_or(key);
    let plain = bare.chars().count() == 1 || bare.ends_with("-9");
    let group = if modified {
        2
    } else if plain {
        0
    } else {
        1
    };
    let upper = key.starts_with('⇧');
    (group, bare.to_lowercase(), upper)
}

/// Load a preset by name: a user file in `~/.ply/keymaps/` shadows a
/// built-in; otherwise a path. Anything unresolvable falls back to the
/// built-in `ply` preset so a typo never leaves the terminal keyless.
fn load_preset(name: &str) -> Keymap {
    let mut km = Keymap::default();
    if !km.apply_preset(name, 0) {
        tracing::warn!(preset = name, "keys: preset not found, using built-in ply");
        km = Keymap::default();
        km.apply_preset("ply", 0);
    }
    km
}

impl Keymap {
    /// Resolve + parse + apply `name` (and whatever it `extends`).
    /// Returns false if the preset couldn't be found or parsed.
    fn apply_preset(&mut self, name: &str, depth: usize) -> bool {
        if depth > 8 {
            tracing::warn!(preset = name, "keys: extends chain too deep (cycle?)");
            return false;
        }
        let Some((source, text)) = ply_config::resolve_keymap(name) else {
            return false;
        };
        let file = match ply_config::parse_keymap_file(&text) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(preset = name, %source, error = %e, "keys: bad preset file");
                return false;
            }
        };
        if let Some(base) = &file.extends
            && !self.apply_preset(base, depth + 1)
        {
            tracing::warn!(preset = name, base, "keys: `extends` target not found");
        }
        tracing::info!(preset = name, %source, "keys: loaded preset");
        self.apply_file(&file);
        true
    }

    /// Apply one parsed preset file on top of whatever is bound already.
    fn apply_file(&mut self, file: &ply_config::KeymapFile) {
        for m in &file.passthrough {
            self.set_passthrough(m);
        }
        for (chord, actions) in &file.direct {
            self.bind_str(None, chord, actions);
            if file.ctrl_shift_alias
                && let Some(ch) = KeyChord::parse(chord)
                && ch.cmd
                && !ch.shift
                && !ch.ctrl
                && !ch.alt
            {
                let alias = KeyChord {
                    cmd: false,
                    ctrl: true,
                    shift: true,
                    ..ch
                };
                let mut acts = Vec::new();
                for a in actions {
                    match ply_palette::parse(a) {
                        Ok(x) => acts.push(x),
                        Err(_) => return,
                    }
                }
                self.bind(None, alias, acts);
            }
        }
        // `[modes."*"]` goes into every non-passthrough mode — inherited
        // ones and the ones this file declares — before the specific
        // tables so those win. Declaring order sets the sidebar order.
        if !file.every_mode.is_empty() {
            let mut targets: Vec<String> = self.mode_order.clone();
            for (m, _) in &file.modes {
                if !targets.contains(m) {
                    targets.push(m.clone());
                }
            }
            for m in targets {
                if file.passthrough.contains(&m) || self.is_passthrough(&m) {
                    continue;
                }
                for (chord, actions) in &file.every_mode {
                    self.bind_str(Some(&m), chord, actions);
                }
            }
        }
        for (mode, binds) in &file.modes {
            for (chord, actions) in binds {
                self.bind_str(Some(mode), chord, actions);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_palette::Direction;

    fn c(s: &str) -> KeyChord {
        KeyChord::parse(s).expect("chord")
    }

    #[test]
    fn parses_chords() {
        let k = KeyChord::parse("ctrl+shift+d").unwrap();
        assert!(k.ctrl && k.shift && !k.cmd);
        assert_eq!(k.key, KeyName::Char('d'));
        let k = KeyChord::parse("D").unwrap();
        assert!(k.shift);
        assert_eq!(k.key, KeyName::Char('d'));
        let k = KeyChord::parse("cmd+?").unwrap();
        assert!(k.cmd && !k.shift);
        assert_eq!(k.key, KeyName::Char('?'));
        assert_eq!(KeyChord::parse("alt+left").unwrap().key, KeyName::Left);
        assert_eq!(KeyChord::parse("ctrl++").unwrap().key, KeyName::Char('+'));
        assert_eq!(KeyChord::parse("f5").unwrap().key, KeyName::F(5));
        assert!(KeyChord::parse("hyper+x").is_none());
        assert!(KeyChord::parse("ab").is_none());
    }

    #[test]
    fn presets_resolve() {
        let km = Keymap::preset("ply");
        assert_eq!(
            km.lookup(None, &KeyChord::parse("cmd+d").unwrap()),
            Some(&[Action::SplitRight][..])
        );
        assert_eq!(
            km.lookup(None, &KeyChord::parse("ctrl+shift+w").unwrap()),
            Some(&[Action::ClosePane][..])
        );
        let km = Keymap::preset("zellij");
        assert_eq!(
            km.lookup(None, &KeyChord::parse("ctrl+p").unwrap()),
            Some(&[Action::Mode("pane".into())][..])
        );
        assert_eq!(
            km.lookup(Some("pane"), &KeyChord::parse("d").unwrap()),
            Some(&[Action::SplitDown, Action::Mode("normal".into())][..])
        );
        assert!(km.is_passthrough("locked"));
        assert!(
            km.lookup(Some("locked"), &KeyChord::parse("d").unwrap())
                .is_none()
        );
        assert_eq!(
            km.lookup(Some("tab"), &KeyChord::parse("3").unwrap()),
            Some(&[Action::GoToTab(3), Action::Mode("normal".into())][..])
        );
        // `[modes."*"]` reached the inherited modes too, but not locked.
        assert_eq!(
            km.lookup(Some("resize"), &c("ctrl+t")),
            Some(&[Action::Mode("tab".into())][..])
        );
        assert!(km.lookup(Some("locked"), &c("ctrl+t")).is_none());
    }

    #[test]
    fn ply_preset_has_group_chords_and_direct_chords() {
        let km = Keymap::preset("ply");
        // The ⌘ chord you already press is the group prefix — there is no
        // separate leader mode any more.
        assert!(!km.has_mode("leader"));
        assert_eq!(
            km.lookup(None, &c("cmd+p")),
            Some(&[Action::Mode("panes".into())][..])
        );
        assert_eq!(
            km.lookup(Some("panes"), &c("s")),
            Some(&[Action::SplitDown, Action::Mode("normal".into())][..])
        );
        assert_eq!(
            km.lookup(Some("panes"), &c("r")),
            Some(&[Action::Mode("resize".into())][..])
        );
        assert_eq!(
            km.lookup(None, &c("cmd+t")),
            Some(&[Action::Mode("tabs".into())][..])
        );
        assert_eq!(
            km.lookup(Some("tabs"), &c("n")),
            Some(&[Action::NewTab, Action::Mode("normal".into())][..])
        );
        assert_eq!(km.lookup(None, &c("cmd+e")), Some(&[Action::Files][..]));
        assert_eq!(
            km.lookup(None, &c("cmd+left")),
            Some(&[Action::Resize(Direction::Left)][..])
        );
        assert_eq!(
            km.lookup(None, &c("cmd+shift+left")),
            Some(&[Action::Focus(Direction::Left)][..])
        );
        assert_eq!(
            km.lookup(None, &c("cmd+3")),
            Some(&[Action::GoToTab(3)][..])
        );
        assert!(km.lookup(None, &c("cmd+shift+d")).is_none());
        assert_eq!(
            km.lookup(None, &c("cmd+shift+p")),
            Some(&[Action::SplitDown][..])
        );
        assert!(km.lookup(None, &c("alt+h")).is_none());
        for m in ["panes", "tabs", "sessions", "go", "resize", "move"] {
            assert!(km.has_mode(m), "ply preset defines the {m} mode");
        }
        // The palette is reachable by the key macOS actually delivers for
        // ⌘⇧; — cmd+; — as well as the chord the docs spell.
        assert_eq!(km.lookup(None, &c("cmd+;")), Some(&[Action::Palette][..]));
        assert_eq!(km.lookup(None, &c("cmd+:")), Some(&[Action::Palette][..]));
    }

    #[test]
    fn custom_file_extends_a_builtin() {
        let text = r#"
extends = "ply"
"cmd+d" = "split down"
[modes."*"]
"ctrl+g" = "mode locked"
[modes.leader]
"d" = ["split down", "normal"]
[modes.extra]
"q" = "quit"
"#;
        let file = ply_config::parse_keymap_file(text).unwrap();
        let mut km = Keymap::default();
        assert!(km.apply_preset("ply", 0));
        km.apply_file(&file);
        assert_eq!(km.lookup(None, &c("cmd+d")), Some(&[Action::SplitDown][..]));
        assert_eq!(
            km.lookup(Some("leader"), &c("d")),
            Some(&[Action::SplitDown, Action::Mode("normal".into())][..])
        );
        // Wildcard landed in inherited and new modes.
        assert_eq!(
            km.lookup(Some("resize"), &c("ctrl+g")),
            Some(&[Action::Mode("locked".into())][..])
        );
        assert_eq!(
            km.lookup(Some("extra"), &c("ctrl+g")),
            Some(&[Action::Mode("locked".into())][..])
        );
        assert_eq!(km.lookup(Some("extra"), &c("q")), Some(&[Action::Quit][..]));
        // Unknown preset falls back to ply instead of an empty map.
        let km = Keymap::preset("no-such-preset");
        assert!(km.lookup(None, &c("cmd+d")).is_some());
    }

    #[test]
    fn config_overrides_and_skips_bad_entries() {
        let keys = ply_config::Keys {
            preset: "ply".into(),
            direct: vec![
                ("cmd+d".into(), vec!["split down".into()]),
                ("bogus+x".into(), vec!["help".into()]),
                ("cmd+y".into(), vec!["frobnicate".into()]),
            ],
            modes: vec![(
                "pane".into(),
                vec![("z".into(), vec!["zoom".into(), "normal".into()])],
            )],
            which_key_delay_ms: 0,
            option_space_escape: false,
        };
        let km = Keymap::from_config(&keys);
        assert_eq!(
            km.lookup(None, &KeyChord::parse("cmd+d").unwrap()),
            Some(&[Action::SplitDown][..])
        );
        assert!(
            km.lookup(None, &KeyChord::parse("cmd+y").unwrap())
                .is_none()
        );
        assert_eq!(
            km.lookup(Some("pane"), &KeyChord::parse("z").unwrap()),
            Some(&[Action::Zoom, Action::Mode("normal".into())][..])
        );
    }

    /// zellij extends ply and owns modes named pane / tab / session; modes
    /// merge per key across presets, so ply's groups must use other names
    /// or Ctrl+o then `!` would wipe every session in the zellij preset.
    #[test]
    fn ply_groups_do_not_leak_into_zellij_modes() {
        let km = Keymap::preset("zellij");
        assert!(km.lookup(Some("session"), &c("!")).is_none());
        assert!(km.lookup(Some("pane"), &c("m")).is_none());
        assert!(km.lookup(Some("tab"), &c("y")).is_none());
        // And ply's own groups still resolve under their own names.
        let km = Keymap::preset("ply");
        assert_eq!(
            km.lookup(Some("sessions"), &c("!")),
            Some(&[Action::ClearAllSessions, Action::Mode("normal".into())][..])
        );
    }

    /// One session picker: the sidebar. ⌘s o (the centre picker's second
    /// door) is gone; ⌘o and zellij's Ctrl+o w run `sessions`, which opens
    /// the sidebar searching, and nothing after it — a trailing `normal`
    /// would close the sidebar it just opened.
    #[test]
    fn cmd_o_is_the_sidebar_and_the_sessions_group_has_no_o() {
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            assert!(km.lookup(Some("sessions"), &c("o")).is_none(), "{preset}");
            assert_eq!(
                km.lookup(None, &c("cmd+o")),
                Some(&[Action::Sessions][..]),
                "{preset}"
            );
            // The group keeps its other letters.
            assert!(km.lookup(Some("sessions"), &c("m")).is_some(), "{preset}");
            assert!(km.lookup(Some("sessions"), &c("!")).is_some(), "{preset}");
        }
        let km = Keymap::preset("zellij");
        assert_eq!(
            km.lookup(None, &c("ctrl+o")),
            Some(&[Action::Mode("session".into())][..])
        );
        assert_eq!(
            km.lookup(Some("session"), &c("w")),
            Some(&[Action::Sessions][..])
        );
        // No binding anywhere chains anything after `sessions`.
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            for map in std::iter::once(&km.direct).chain(km.modes.values()) {
                for (chord, acts) in &map.binds {
                    if let Some(i) = acts.iter().position(|a| *a == Action::Sessions) {
                        assert_eq!(i, acts.len() - 1, "{preset} {chord:?}");
                    }
                }
            }
        }
    }

    /// ⌃⌘f is the window's fullscreen in every preset (zellij extends
    /// ply), and the old `fullscreen` alias for pane zoom is gone.
    #[test]
    fn ctrl_cmd_f_fullscreens_the_window() {
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            assert_eq!(
                km.lookup(None, &c("ctrl+cmd+f")),
                Some(&[Action::ToggleFullscreen][..]),
                "{preset}"
            );
        }
    }

    /// ⌘g x asks the AI to fix the last failed command. zellij extends
    /// ply and has no `go` of its own, so it inherits the chord while its
    /// own modes keep their `x`.
    #[test]
    fn cmd_g_x_fixes_the_last_command() {
        let fix = [Action::FixLast, Action::Mode("normal".into())];
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            assert_eq!(km.lookup(Some("go"), &c("x")), Some(&fix[..]), "{preset}");
        }
        let km = Keymap::preset("zellij");
        let close = |a: Action| Some(vec![a, Action::Mode("normal".into())]);
        assert_eq!(
            km.lookup(Some("pane"), &c("x")).map(<[_]>::to_vec),
            close(Action::ClosePane)
        );
        assert_eq!(
            km.lookup(Some("tab"), &c("x")).map(<[_]>::to_vec),
            close(Action::CloseTab)
        );
        // The generated help lists it under go, and so does the sheet.
        let km = Keymap::preset("ply");
        assert!(go_row(&km, "x", "fix last command"));
        assert!(
            km.which_key(Some("go"))
                .iter()
                .any(|e| e.key == "X" && e.desc == "fix last command")
        );
    }

    /// ⌘g r and ⌘g d open the history and directory pickers, in ply and
    /// in zellij (which inherits `go`), and the generated help lists both.
    #[test]
    fn cmd_g_r_and_d_open_the_history_pickers() {
        let normal = Action::Mode("normal".into());
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            assert_eq!(
                km.lookup(Some("go"), &c("r")),
                Some(&[Action::History, normal.clone()][..]),
                "{preset}"
            );
            assert_eq!(
                km.lookup(Some("go"), &c("d")),
                Some(&[Action::Dirs, normal.clone()][..]),
                "{preset}"
            );
        }
        let km = Keymap::preset("ply");
        for (key, label) in [("r", "command history"), ("d", "recent directories")] {
            assert!(go_row(&km, key, label), "{key}");
        }
    }

    /// The help's `go` group has a row `key  label`.
    fn go_row(km: &Keymap, key: &str, label: &str) -> bool {
        crate::help::build(km)
            .rows()
            .iter()
            .any(|r| r.group.starts_with("go ") && r.keys == key && r.what == label)
    }

    #[test]
    fn help_collapses_aliases_and_hides_back() {
        let rows = |km: &Keymap| -> Vec<(String, String, String)> {
            crate::help::build(km)
                .rows()
                .iter()
                .map(|r| (r.group.clone(), r.keys.clone(), r.what.clone()))
                .collect()
        };
        let km = Keymap::preset("ply");
        let h = rows(&km);
        // ⌘e and ⌘g f both open the file picker: one row in each place
        // (the direct chords, the go group), and the Type row lists both.
        assert_eq!(
            h.iter()
                .filter(|(g, _, w)| g.is_empty() && w == "open file")
                .count(),
            0
        );
        assert!(h.iter().any(|(_, k, _)| k == "cmd+e, cmd+g f"), "{h:?}");
        // Nine tab chords fold into one row.
        assert!(
            h.iter()
                .any(|(g, k, w)| g.is_empty() && k == "cmd+1-9" && w == "go to tab 1-9")
        );
        assert!(!h.iter().any(|(_, _, w)| w == "tab 2"));
        assert!(
            h.iter()
                .any(|(g, k, w)| g.starts_with("tabs ") && k == "1-9" && w == "go to tab 1-9")
        );
        // Esc / Enter → normal is one row, not one per group.
        assert_eq!(h.iter().filter(|(_, k, _)| k == "esc, enter").count(), 1);
        let km = Keymap::preset("zellij");
        let h = rows(&km);
        assert!(
            h.iter()
                .any(|(g, k, w)| g.starts_with("pane ") && k == "d" && w == "split ↓"),
            "{h:?}"
        );
    }

    #[test]
    fn master_layout_chords_resolve_in_every_preset() {
        use ply_palette::Action;
        let c = |s: &str| KeyChord::parse(s).unwrap();
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            // ⌘⏎ is a direct chord in both: zellij extends ply.
            assert_eq!(
                km.lookup(None, &c("cmd+enter")),
                Some(&[Action::Promote][..]),
                "{preset}"
            );
            assert_eq!(
                km.lookup(Some("panes"), &c("t")),
                Some(
                    &[
                        Action::Layout("master".into()),
                        Action::Mode("normal".into())
                    ][..]
                ),
                "{preset}"
            );
            assert_eq!(
                km.lookup(Some("panes"), &c("p")),
                Some(&[Action::Promote, Action::Mode("normal".into())][..]),
                "{preset}"
            );
            // dwm's incnmaster: = and + grow the master column, - shrinks.
            for key in ["=", "+"] {
                assert_eq!(
                    km.lookup(Some("panes"), &c(key)),
                    Some(&[Action::Masters(1), Action::Mode("normal".into())][..]),
                    "{preset} {key}"
                );
            }
            assert_eq!(
                km.lookup(Some("panes"), &c("-")),
                Some(&[Action::Masters(-1), Action::Mode("normal".into())][..]),
                "{preset}"
            );
        }
        // And the sheet spells them out.
        let km = Keymap::preset("ply");
        let panes = km.which_key(Some("panes"));
        assert!(
            panes
                .iter()
                .any(|e| e.key == "T" && e.desc == "layout master")
        );
        assert!(
            panes
                .iter()
                .any(|e| e.key == "P" && e.desc == "promote to master")
        );
        assert!(panes.iter().any(|e| e.desc == "more master panes"));
        assert!(panes.iter().any(|e| e.desc == "fewer master panes"));
    }

    #[test]
    fn which_key_top_level_drops_cmd_and_marks_prefixes() {
        let km = Keymap::preset("ply");
        let top = km.which_key(None);
        let find = |k: &str| top.iter().find(|e| e.key == k).cloned();
        // ⌘ is held while this level shows, so the panel says `D`.
        let d = find("D").expect("cmd+d shows as D");
        assert_eq!(d.desc, "split →");
        assert!(!d.prefix);
        assert!(top.iter().all(|e| !e.key.starts_with('⌘')));
        let p = find("P").expect("cmd+p shows as P");
        assert_eq!((p.desc.as_str(), p.prefix), ("+panes", true));
        assert!(find("1-9").is_some(), "tab chords fold without the ⌘");
        // Alphabetical, lowercase before its shifted twin, plain keys
        // before named ones.
        let keys: Vec<&str> = top.iter().map(|e| e.key.as_str()).collect();
        let pos = |k: &str| keys.iter().position(|x| *x == k).unwrap();
        assert!(pos("D") < pos("E") && pos("E") < pos("P") && pos("P") < pos("⇧P"));
        assert!(pos("Z") < pos("←"));
        // The help spells chords the way keymap files do.
        assert!(
            crate::help::build(&km)
                .rows()
                .iter()
                .any(|r| r.keys == "cmd+p" && r.what.starts_with("panes group"))
        );
    }

    #[test]
    fn sticky_modes_are_the_ones_that_stay_until_esc() {
        // The hidden tab bar badges these: their keys repeat, so you
        // must be able to see you are still in one.
        let km = Keymap::preset("ply");
        for m in ["panes", "tabs", "sessions", "go"] {
            assert!(!km.is_sticky(m), "{m} takes one letter and leaves");
        }
        assert!(km.is_sticky("resize"));
        assert!(km.is_sticky("move"));
        assert!(!km.is_sticky("nonesuch"));
        let km = Keymap::preset("zellij");
        assert!(km.is_sticky("pane"), "hjkl move focus and stay");
        assert!(km.is_sticky("tab"));
        assert!(km.is_sticky("locked"), "passthrough");
        assert!(km.is_sticky("resize"));
        assert!(!km.is_sticky("tabs"), "ply's groups are still groups");
    }

    #[test]
    fn which_key_mode_level_keeps_prefix_and_path() {
        let km = Keymap::preset("ply");
        let panes = km.which_key(Some("panes"));
        let r = panes.iter().find(|e| e.key == "R").expect("r is bound");
        assert_eq!((r.desc.as_str(), r.prefix), ("+resize", true));
        let s = panes.iter().find(|e| e.key == "S").expect("s is bound");
        assert_eq!((s.desc.as_str(), s.prefix), ("split ↓", false));
        // Esc / Enter → normal are chrome, not entries.
        assert!(panes.iter().all(|e| e.key != "Esc" && e.key != "Enter"));
        assert_eq!(km.mode_path("panes"), vec!["⌘P"]);
        assert_eq!(km.mode_path("resize"), vec!["⌘P", "R"]);
        assert!(km.mode_path("nowhere").is_empty());
        let km = Keymap::preset("zellij");
        assert_eq!(km.mode_path("pane"), vec!["Ctrl+P"]);
        let pane = km.which_key(Some("pane"));
        assert!(pane.iter().any(|e| e.key == "D" && e.desc == "split ↓"));
    }
}
