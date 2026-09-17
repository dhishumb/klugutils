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

    /// Compact display for hint bars: `⌘⇧D`, `Ctrl+G`, `Alt+←`.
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
    /// Insertion order, for stable hint bars.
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

    /// Actions for a chord in the given key mode (`None` = normal).
    pub fn lookup(&self, mode: Option<&str>, chord: &KeyChord) -> Option<&[Action]> {
        let map = match mode {
            None => &self.direct,
            Some(m) => self.modes.get(m)?,
        };
        map.binds.get(chord).map(|v| v.as_slice())
    }

    /// Sections for the help overlay: every direct chord, then each key
    /// mode's bindings.
    pub fn help_sections(&self) -> Vec<(String, Vec<(String, String)>)> {
        let mut out = vec![("Key bindings".to_string(), self.hints(None))];
        for m in &self.mode_order {
            let entry = self
                .direct
                .order
                .iter()
                .find(|c| {
                    self.direct
                        .binds
                        .get(c)
                        .map(|a| a.iter().any(|x| matches!(x, Action::Mode(n) if n == m)))
                        .unwrap_or(false)
                })
                .map(|c| format!(" (enter with {})", c.display()))
                .unwrap_or_default();
            out.push((format!("{m} mode{entry}"), self.hints(Some(m))));
        }
        out
    }

    /// `(chord, label)` pairs for the hint bar: the active mode's binds,
    /// or the direct chords in normal mode.
    pub fn hints(&self, mode: Option<&str>) -> Vec<(String, String)> {
        let map = match mode {
            None => &self.direct,
            Some(m) => match self.modes.get(m) {
                Some(mm) => mm,
                None => return Vec::new(),
            },
        };
        let mut out: Vec<(String, String)> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut tab_chip: Option<usize> = None;
        let mut tab_first = String::new();
        for chord in &map.order {
            let Some(actions) = map.binds.get(chord) else {
                continue;
            };
            let label: Vec<String> = actions
                .iter()
                .filter(
                    |a| !matches!(a, Action::Mode(m) if m == "normal" || Some(m.as_str()) == mode),
                )
                .map(|a| a.label())
                .collect();
            if label.is_empty() {
                continue;
            }
            let label = label.join(" + ");
            // `tab 1` … `tab 9` fold into one "⌘1-9 / tab 1-9" chip
            // instead of nine that say the same thing.
            if let Some(Action::GoToTab(n)) = actions.first() {
                match tab_chip {
                    Some(i) => {
                        let (key, lbl) = &mut out[i];
                        *key = format!("{}-{n}", tab_first);
                        *lbl = format!("tab 1-{n}");
                    }
                    None => {
                        tab_first = chord.display();
                        tab_chip = Some(out.len());
                        out.push((tab_first.clone(), label));
                    }
                }
                continue;
            }
            // Collapse aliases (cmd+p / cmd+t → "open file") to one chip.
            if seen.contains(&label) {
                continue;
            }
            seen.push(label.clone());
            out.push((chord.display(), label));
        }
        out
    }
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

    #[test]
    fn hints_collapse_aliases_and_hide_back() {
        let km = Keymap::preset("ply");
        let h = km.hints(None);
        assert!(h.iter().filter(|(_, l)| l == "open file").count() == 1);
        // Nine tab chords fold into one chip.
        assert!(h.iter().any(|(k, l)| k == "⌘1-9" && l == "tab 1-9"));
        assert!(!h.iter().any(|(_, l)| l == "tab 2"));
        let h = km.hints(Some("tabs"));
        assert!(h.iter().any(|(k, l)| k == "1-9" && l == "tab 1-9"));
        let km = Keymap::preset("zellij");
        let h = km.hints(Some("pane"));
        assert!(h.iter().any(|(k, l)| k == "D" && l == "split ↓"));
    }
}
