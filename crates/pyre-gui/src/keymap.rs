//! Key bindings: chords → actions, with optional zellij-style key modes.
//!
//! Two shapes coexist:
//!
//! * **Direct chords** (`cmd+d`, `ctrl+shift+p`) run their actions from
//!   normal terminal input. This is pyre's own default.
//! * **Key modes** (`ctrl+p` → "pane" mode, then `d` splits down): a
//!   chord switches the mode, plain keys inside the mode run actions, and
//!   `Mode("normal")` leaves. While a mode is active unbound keys are
//!   swallowed, except in a *passthrough* mode ("locked"), where every key
//!   goes to the terminal until the unlock chord.
//!
//! Presets: `pyre` (the ⌘ chords) and `zellij` (zellij's default modes on
//! top of the ⌘ chords). `[keys]` in config.toml picks a preset and adds
//! or overrides bindings.

use std::collections::HashMap;

use pyre_palette::{Action, Direction};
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
        match name.to_ascii_lowercase().as_str() {
            "zellij" => zellij_preset(),
            _ => pyre_preset(),
        }
    }

    /// Build from config: preset + overrides. Bad chords or action names
    /// are logged and skipped so a typo never locks the user out.
    pub fn from_config(keys: &pyre_config::Keys) -> Keymap {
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
            match pyre_palette::parse(a) {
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
        for chord in &map.order {
            let Some(actions) = map.binds.get(chord) else {
                continue;
            };
            let label: Vec<String> = actions
                .iter()
                .filter(|a| !matches!(a, Action::Mode(m) if m == "normal"))
                .map(|a| a.label())
                .collect();
            if label.is_empty() {
                continue;
            }
            let label = label.join(" + ");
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

fn c(s: &str) -> KeyChord {
    KeyChord::parse(s).expect("preset chord")
}

/// pyre's ⌘ chords (Ctrl+Shift as the non-mac alias where it doesn't
/// collide with a ⇧ chord).
fn pyre_preset() -> Keymap {
    use Action::*;
    let mut km = Keymap::default();
    let binds: Vec<(&str, Vec<Action>)> = vec![
        ("cmd+?", vec![Help]),
        ("cmd+/", vec![Help]),
        ("cmd+r", vec![RenamePane]),
        ("cmd+shift+k", vec![CopyMode]),
        ("cmd+.", vec![ToggleHints]),
        ("cmd+shift+p", vec![Palette]),
        ("cmd+p", vec![Files]),
        ("cmd+t", vec![Files]),
        ("cmd+f", vec![Ripgrep]),
        ("cmd+o", vec![Sessions]),
        ("cmd+b", vec![ToggleDecorations]),
        ("cmd+d", vec![SplitRight]),
        ("cmd+shift+d", vec![SplitDown]),
        ("cmd+w", vec![ClosePane]),
        ("cmd+shift+m", vec![ToggleMaximize]),
        ("cmd+shift+x", vec![ClearAllSessions]),
        ("cmd+i", vec![AiRight]),
        ("cmd+shift+i", vec![AiDown]),
        ("cmd+h", vec![Focus(Direction::Left)]),
        ("cmd+j", vec![Focus(Direction::Down)]),
        ("cmd+k", vec![Focus(Direction::Up)]),
        ("cmd+l", vec![Focus(Direction::Right)]),
        ("cmd+shift+left", vec![Resize(Direction::Left)]),
        ("cmd+shift+right", vec![Resize(Direction::Right)]),
        ("cmd+shift+up", vec![Resize(Direction::Up)]),
        ("cmd+shift+down", vec![Resize(Direction::Down)]),
        ("cmd+shift+f", vec![Search]),
        ("cmd+up", vec![PromptPrev]),
        ("cmd+down", vec![PromptNext]),
    ];
    for (chord, actions) in binds {
        let ch = c(chord);
        km.bind(None, ch, actions.clone());
        if !ch.shift {
            // Ctrl+Shift alias for the non-⌘ crowd.
            let alias = KeyChord {
                cmd: false,
                ctrl: true,
                shift: true,
                ..ch
            };
            km.bind(None, alias, actions);
        }
    }
    km
}

/// zellij's default modes on top of the pyre chords.
fn zellij_preset() -> Keymap {
    use Action::*;
    let mut km = pyre_preset();
    let normal = || Mode("normal".into());
    let modes = ["pane", "tab", "resize", "move", "scroll", "session", "tmux"];
    let switches: Vec<(&str, &str)> = vec![
        ("ctrl+p", "pane"),
        ("ctrl+t", "tab"),
        ("ctrl+n", "resize"),
        ("ctrl+h", "move"),
        ("ctrl+s", "scroll"),
        ("ctrl+o", "session"),
        ("ctrl+b", "tmux"),
    ];
    // Direct (normal mode).
    for (chord, mode) in &switches {
        km.bind(None, c(chord), vec![Mode((*mode).into())]);
    }
    km.bind(None, c("ctrl+g"), vec![Mode("locked".into())]);
    km.bind(None, c("ctrl+q"), vec![Quit]);
    for (chord, dir) in [
        ("alt+h", Direction::Left),
        ("alt+j", Direction::Down),
        ("alt+k", Direction::Up),
        ("alt+l", Direction::Right),
        ("alt+left", Direction::Left),
        ("alt+down", Direction::Down),
        ("alt+up", Direction::Up),
        ("alt+right", Direction::Right),
    ] {
        km.bind(None, c(chord), vec![Focus(dir)]);
    }
    km.bind(None, c("alt+n"), vec![NewPane]);
    km.bind(None, c("alt+="), vec![ResizeGrow]);
    km.bind(None, c("alt++"), vec![ResizeGrow]);
    km.bind(None, c("alt+-"), vec![ResizeShrink]);
    km.bind(None, c("alt+i"), vec![MoveTab(Direction::Left)]);
    km.bind(None, c("alt+o"), vec![MoveTab(Direction::Right)]);

    // Locked: everything passes through except the unlock chord.
    km.set_passthrough("locked");
    km.bind(Some("locked"), c("ctrl+g"), vec![normal()]);

    // Shared across every non-locked mode: mode switches, Esc/Enter home.
    for m in modes {
        for (chord, mode) in &switches {
            let target: Action = if *mode == m {
                normal()
            } else {
                Mode((*mode).into())
            };
            km.bind(Some(m), c(chord), vec![target]);
        }
        km.bind(Some(m), c("ctrl+g"), vec![Mode("locked".into())]);
        km.bind(Some(m), c("esc"), vec![normal()]);
        km.bind(Some(m), c("enter"), vec![normal()]);
    }

    // pane
    for (chord, dir) in [
        ("h", Direction::Left),
        ("j", Direction::Down),
        ("k", Direction::Up),
        ("l", Direction::Right),
        ("left", Direction::Left),
        ("down", Direction::Down),
        ("up", Direction::Up),
        ("right", Direction::Right),
    ] {
        km.bind(Some("pane"), c(chord), vec![Focus(dir)]);
    }
    km.bind(Some("pane"), c("p"), vec![FocusNext]);
    km.bind(Some("pane"), c("n"), vec![NewPane, normal()]);
    km.bind(Some("pane"), c("d"), vec![SplitDown, normal()]);
    km.bind(Some("pane"), c("r"), vec![SplitRight, normal()]);
    km.bind(Some("pane"), c("x"), vec![ClosePane, normal()]);
    km.bind(Some("pane"), c("f"), vec![Zoom, normal()]);
    km.bind(Some("pane"), c("c"), vec![RenamePane, normal()]);
    km.bind(Some("pane"), c("w"), vec![ToggleFloating, normal()]);
    km.bind(Some("pane"), c("e"), vec![FloatPane, normal()]);
    // tmux prefix-space: cycle the preset layouts (stays in the mode).
    km.bind(Some("pane"), c("space"), vec![Layout("next".into())]);
    // Stacked panes: `s` toggles, `S` stacks a new shell on the pane.
    km.bind(Some("pane"), c("s"), vec![StackPane, normal()]);
    km.bind(Some("pane"), c("S"), vec![NewStackedPane, normal()]);
    km.bind(None, c("alt+s"), vec![StackPane]);
    km.bind(None, c("alt+f"), vec![ToggleFloating]);

    // tab
    for chord in ["h", "k", "left", "up"] {
        km.bind(Some("tab"), c(chord), vec![PrevTab]);
    }
    for chord in ["j", "l", "right", "down"] {
        km.bind(Some("tab"), c(chord), vec![NextTab]);
    }
    for n in 1..=9u8 {
        km.bind(Some("tab"), c(&n.to_string()), vec![GoToTab(n), normal()]);
    }
    km.bind(Some("tab"), c("n"), vec![NewTab, normal()]);
    km.bind(Some("tab"), c("x"), vec![CloseTab, normal()]);
    km.bind(Some("tab"), c("r"), vec![RenameTab, normal()]);
    km.bind(Some("tab"), c("s"), vec![ToggleSync, normal()]);
    km.bind(Some("tab"), c("b"), vec![BreakPane, normal()]);

    // resize
    for (chord, dir) in [
        ("h", Direction::Left),
        ("j", Direction::Down),
        ("k", Direction::Up),
        ("l", Direction::Right),
        ("left", Direction::Left),
        ("down", Direction::Down),
        ("up", Direction::Up),
        ("right", Direction::Right),
    ] {
        km.bind(Some("resize"), c(chord), vec![Resize(dir)]);
    }
    km.bind(Some("resize"), c("+"), vec![ResizeGrow]);
    km.bind(Some("resize"), c("="), vec![ResizeGrow]);
    km.bind(Some("resize"), c("-"), vec![ResizeShrink]);

    // move: swap the focused pane with a neighbour.
    for (chord, dir) in [
        ("h", Direction::Left),
        ("j", Direction::Down),
        ("k", Direction::Up),
        ("l", Direction::Right),
        ("left", Direction::Left),
        ("down", Direction::Down),
        ("up", Direction::Up),
        ("right", Direction::Right),
    ] {
        km.bind(Some("move"), c(chord), vec![MovePane(Some(dir))]);
    }
    km.bind(Some("move"), c("n"), vec![MovePane(None)]);
    // Floats: Shift+direction nudges the float instead of swapping.
    for (chord, dir) in [
        ("H", Direction::Left),
        ("J", Direction::Down),
        ("K", Direction::Up),
        ("L", Direction::Right),
    ] {
        km.bind(Some("move"), c(chord), vec![MoveFloat(dir)]);
    }
    km.bind(Some("resize"), c("f"), vec![ResizeFloatGrow]);
    km.bind(Some("resize"), c("F"), vec![ResizeFloatShrink]);
    km.bind(Some("move"), c("tab"), vec![MovePane(None)]);

    // scroll
    km.bind(Some("scroll"), c("j"), vec![ScrollDown]);
    km.bind(Some("scroll"), c("k"), vec![ScrollUp]);
    km.bind(Some("scroll"), c("down"), vec![ScrollDown]);
    km.bind(Some("scroll"), c("up"), vec![ScrollUp]);
    km.bind(Some("scroll"), c("d"), vec![ScrollHalfDown]);
    km.bind(Some("scroll"), c("u"), vec![ScrollHalfUp]);
    for chord in ["ctrl+f", "pagedown", "l", "right"] {
        km.bind(Some("scroll"), c(chord), vec![ScrollPageDown]);
    }
    for chord in ["ctrl+b", "pageup", "h", "left"] {
        km.bind(Some("scroll"), c(chord), vec![ScrollPageUp]);
    }
    km.bind(Some("scroll"), c("ctrl+c"), vec![ScrollBottom, normal()]);
    km.bind(Some("scroll"), c("s"), vec![Search, normal()]);
    km.bind(Some("scroll"), c("/"), vec![Search, normal()]);
    km.bind(Some("scroll"), c("["), vec![PromptPrev]);
    km.bind(Some("scroll"), c("]"), vec![PromptNext]);

    // session
    km.bind(Some("session"), c("w"), vec![Sessions, normal()]);

    // tmux
    km.bind(Some("tmux"), c("\""), vec![SplitDown, normal()]);
    km.bind(Some("tmux"), c("%"), vec![SplitRight, normal()]);
    km.bind(Some("tmux"), c("c"), vec![NewTab, normal()]);
    km.bind(Some("tmux"), c("x"), vec![ClosePane, normal()]);
    km.bind(Some("tmux"), c(","), vec![RenameTab, normal()]);
    km.bind(Some("tmux"), c("["), vec![Mode("scroll".into())]);
    km.bind(Some("tmux"), c("z"), vec![Zoom, normal()]);
    km.bind(Some("tmux"), c("n"), vec![NextTab, normal()]);
    km.bind(Some("tmux"), c("p"), vec![PrevTab, normal()]);
    for (chord, dir) in [
        ("h", Direction::Left),
        ("j", Direction::Down),
        ("k", Direction::Up),
        ("l", Direction::Right),
        ("left", Direction::Left),
        ("down", Direction::Down),
        ("up", Direction::Up),
        ("right", Direction::Right),
    ] {
        km.bind(Some("tmux"), c(chord), vec![Focus(dir), normal()]);
    }
    km
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let km = Keymap::preset("pyre");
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
    }

    #[test]
    fn config_overrides_and_skips_bad_entries() {
        let keys = pyre_config::Keys {
            preset: "pyre".into(),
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

    #[test]
    fn hints_collapse_aliases_and_hide_back() {
        let km = Keymap::preset("pyre");
        let h = km.hints(None);
        assert!(h.iter().filter(|(_, l)| l == "open file").count() == 1);
        let km = Keymap::preset("zellij");
        let h = km.hints(Some("pane"));
        assert!(h.iter().any(|(k, l)| k == "D" && l == "split ↓"));
    }
}
