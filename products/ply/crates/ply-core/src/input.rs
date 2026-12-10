// Key → PTY byte translation.
//
// Expressed in terms of a small abstract `Key` so the GUI crate can plug
// in winit-native key events without dragging crossterm into ply-core.
//
// Two encodings are supported, selected per pane by `KeyEncoding`:
//
// * **Legacy xterm.** What every terminal has done since the 90s. Modified
//   arrows / function keys carry an xterm modifier parameter
//   (`CSI 1 ; m A`), Alt is an ESC prefix, Ctrl+letter is the C0 byte.
//   Ctrl+Enter, Shift+Enter, Ctrl+Shift+letter etc. are *not* expressible.
// * **Kitty keyboard protocol, level 1** ("disambiguate escape codes").
//   Opted into by the application via `CSI > 1 u`. Esc and every
//   Ctrl / Alt modified key become `CSI codepoint ; mods u`, which is what
//   nvim, helix, fish and kitty-aware TUIs use to tell Ctrl+i from Tab or
//   Esc from the start of an escape sequence. Legacy functional keys
//   (arrows, Home, F-keys) keep their legacy CSI forms in this level.

use std::fmt;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    /// xterm / Kitty modifier parameter: `1 + shift(1) + alt(2) + ctrl(4)`.
    /// Returns `None` when no modifier is held (the parameter is omitted).
    fn param(self) -> Option<u8> {
        let bits = (self.shift as u8) | ((self.alt as u8) << 1) | ((self.ctrl as u8) << 2);
        if bits == 0 { None } else { Some(1 + bits) }
    }
}

/// Per-pane state that changes how keys are encoded. Read off the pane's
/// terminal parser right before translating each key event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyEncoding {
    /// DECCKM (`CSI ? 1 h`): arrows / Home / End use the `ESC O x` SS3
    /// forms instead of `CSI x`. Set by vim, less, most curses apps.
    pub app_cursor: bool,
    /// Kitty keyboard protocol flags currently in effect for the pane.
    /// Only bit 0 (disambiguate) is honoured today.
    pub kitty_flags: u8,
    /// `[keys] option_space = "escape"`: Option+Space keeps the legacy
    /// `ESC SP`. Off (the default), it is a plain space unless the
    /// program asked for the kitty protocol. Not pane state: the GUI
    /// fills it from the config.
    pub alt_space_escape: bool,
}

impl KeyEncoding {
    pub const KITTY_DISAMBIGUATE: u8 = 0b1;

    fn disambiguate(self) -> bool {
        self.kitty_flags & Self::KITTY_DISAMBIGUATE != 0
    }

    /// The encoding in words, for the key probe: `legacy`, `legacy,
    /// application cursor keys`, `kitty flags 1`, and the Option+Space
    /// setting when it changes anything.
    pub fn describe(self) -> String {
        let mut s = if self.kitty_flags != 0 {
            format!("kitty flags {}", self.kitty_flags)
        } else {
            "legacy".to_string()
        };
        if self.app_cursor && !self.disambiguate() {
            s.push_str(", application cursor keys");
        }
        if self.alt_space_escape && !self.disambiguate() {
            s.push_str(", option_space = escape");
        }
        s
    }
}

/// Bytes as a person reads them: `ESC [ 3 2 ; 3 u` comes out as
/// `CSI 32;3u`, a lone `ESC` as `ESC`, control bytes by name (`NUL`,
/// `CR`, `^A`), a space as `SP`, printable text as itself, anything
/// else as hex. What the key probe shows for each key.
pub fn escape_bytes(bytes: &[u8]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // `ESC [` is CSI; the parameters and final byte stay together.
        if b == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            let mut j = i + 2;
            while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                j += 1;
            }
            let end = (j + 1).min(bytes.len());
            out.push(format!(
                "CSI {}",
                String::from_utf8_lossy(&bytes[i + 2..end])
            ));
            i = end;
            continue;
        }
        if b == 0x1b && bytes.get(i + 1) == Some(&b'O') && i + 2 < bytes.len() {
            out.push(format!("SS3 {}", bytes[i + 2] as char));
            i += 3;
            continue;
        }
        let word = match b {
            0x00 => "NUL".to_string(),
            0x08 => "BS".to_string(),
            0x09 => "TAB".to_string(),
            0x0a => "LF".to_string(),
            0x0d => "CR".to_string(),
            0x1b => "ESC".to_string(),
            0x20 => "SP".to_string(),
            0x7f => "DEL".to_string(),
            0x01..=0x1f => format!("^{}", (b + 0x40) as char),
            0x21..=0x7e => (b as char).to_string(),
            _ => {
                // A UTF-8 character typed with Option (`å`): show it, and
                // its bytes, since those are what the shell receives.
                let len = match b {
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => 1,
                };
                let end = (i + len).min(bytes.len());
                let hex: Vec<String> = bytes[i..end].iter().map(|x| format!("{x:02x}")).collect();
                let word = match std::str::from_utf8(&bytes[i..end]) {
                    Ok(s) if len > 1 => format!("{s} ({})", hex.join(" ")),
                    _ => format!("0x{}", hex.join(" 0x")),
                };
                out.push(word);
                i = end;
                continue;
            }
        };
        out.push(word);
        i += 1;
    }
    out.join(" ")
}

#[derive(Debug, Clone)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    BackTab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char(c) => write!(f, "{c}"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// `CSI 1 ; m <letter>` style key (arrows, Home, End, F1–F4). With no
/// modifier the short form is used; in DECCKM application mode the short
/// form is `ESC O <letter>` (the Kitty protocol never uses SS3 forms).
fn letter_key(out: &mut Vec<u8>, letter: u8, mods: Mods, enc: KeyEncoding) {
    match mods.param() {
        Some(m) => out.extend_from_slice(format!("\x1b[1;{m}{}", letter as char).as_bytes()),
        None if enc.app_cursor && !enc.disambiguate() => {
            out.extend_from_slice(&[0x1b, b'O', letter]);
        }
        None => out.extend_from_slice(&[0x1b, b'[', letter]),
    }
}

/// `CSI n ; m ~` style key (Insert, Delete, PgUp/PgDn, F5+).
fn tilde_key(out: &mut Vec<u8>, n: u8, mods: Mods) {
    match mods.param() {
        Some(m) => out.extend_from_slice(format!("\x1b[{n};{m}~").as_bytes()),
        None => out.extend_from_slice(format!("\x1b[{n}~").as_bytes()),
    }
}

/// Kitty `CSI codepoint ; mods u`.
fn csi_u(out: &mut Vec<u8>, codepoint: u32, mods: Mods) {
    match mods.param() {
        Some(m) => out.extend_from_slice(format!("\x1b[{codepoint};{m}u").as_bytes()),
        None => out.extend_from_slice(format!("\x1b[{codepoint}u").as_bytes()),
    }
}

/// F1–F4 are SS3 letters (`ESC O P` …), F5+ are tilde numbers.
fn fkey_letter(n: u8) -> Option<u8> {
    match n {
        1 => Some(b'P'),
        2 => Some(b'Q'),
        3 => Some(b'R'),
        4 => Some(b'S'),
        _ => None,
    }
}

fn fkey_tilde(n: u8) -> Option<u8> {
    Some(match n {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        13 => 25,
        14 => 26,
        15 => 28,
        16 => 29,
        17 => 31,
        18 => 32,
        19 => 33,
        20 => 34,
        _ => return None,
    })
}

pub fn key_to_bytes(key: &Key, mods: Mods, enc: KeyEncoding) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let disambiguate = enc.disambiguate();

    match key {
        // Option+Space (and Option+Shift+Space) with no Ctrl and no
        // kitty protocol: a plain space. `ESC SP` is what xterm sends,
        // but no shell binds it to anything that inserts — zsh's emacs
        // keymap runs expand-history and the space is gone — and with
        // a window manager whose leader is Option, Option is often still
        // down when Space is typed. A program that wants the key asks
        // for the kitty protocol and gets `CSI 32;3u` below.
        Key::Char(' ') if mods.alt && !mods.ctrl && !disambiguate && !enc.alt_space_escape => {
            out.push(b' ');
        }
        Key::Char(c) => {
            if disambiguate && (mods.ctrl || mods.alt) {
                // Kitty: the *unshifted* codepoint plus the modifier
                // parameter. Shift alone stays legacy text.
                let cp = c.to_lowercase().next().unwrap_or(*c) as u32;
                csi_u(&mut out, cp, mods);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                if mods.ctrl {
                    let upper = c.to_ascii_uppercase();
                    if ('@'..='_').contains(&upper) {
                        out.push((upper as u8) & 0x1f);
                    } else if *c == ' ' {
                        out.push(0);
                    } else {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                } else {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        // Enter / Tab / Backspace keep their legacy byte when unmodified
        // even in Kitty mode (the spec carves them out so `reset` still
        // works after a crashed program leaves the mode on). With any
        // modifier they get the CSI u form so Shift+Enter, Ctrl+Tab etc.
        // become distinguishable.
        Key::Enter => {
            if disambiguate && mods.param().is_some() {
                csi_u(&mut out, 13, mods);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(b'\r');
            }
        }
        Key::Tab => {
            if disambiguate && mods.param().is_some() {
                csi_u(&mut out, 9, mods);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(b'\t');
            }
        }
        Key::BackTab => {
            let m = Mods {
                shift: true,
                ..mods
            };
            if disambiguate {
                csi_u(&mut out, 9, m);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.extend_from_slice(b"\x1b[Z");
            }
        }
        Key::Backspace => {
            if disambiguate && mods.param().is_some() {
                csi_u(&mut out, 127, mods);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                // Ctrl+Backspace → BS (0x08) in legacy terminals so readline
                // / zsh can bind it to backward-kill-word.
                out.push(if mods.ctrl { 0x08 } else { 0x7f });
            }
        }
        Key::Escape => {
            if disambiguate {
                csi_u(&mut out, 27, mods);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(0x1b);
            }
        }
        Key::Up => letter_key(&mut out, b'A', mods, enc),
        Key::Down => letter_key(&mut out, b'B', mods, enc),
        Key::Right => letter_key(&mut out, b'C', mods, enc),
        Key::Left => letter_key(&mut out, b'D', mods, enc),
        Key::Home => letter_key(&mut out, b'H', mods, enc),
        Key::End => letter_key(&mut out, b'F', mods, enc),
        Key::Insert => tilde_key(&mut out, 2, mods),
        Key::Delete => tilde_key(&mut out, 3, mods),
        Key::PageUp => tilde_key(&mut out, 5, mods),
        Key::PageDown => tilde_key(&mut out, 6, mods),
        Key::F(n) => {
            if let Some(letter) = fkey_letter(*n) {
                // F1–F4 are always SS3 when unmodified (not gated on DECCKM).
                match mods.param() {
                    Some(m) => {
                        out.extend_from_slice(format!("\x1b[1;{m}{}", letter as char).as_bytes())
                    }
                    None => out.extend_from_slice(&[0x1b, b'O', letter]),
                }
            } else if let Some(t) = fkey_tilde(*n) {
                tilde_key(&mut out, t, mods);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Press,
    Release,
    Drag,
    Move,
}

/// SGR-encoded mouse event (DEC mode 1006). Returns the wire bytes the PTY expects.
pub fn mouse_to_bytes_sgr(
    button: MouseButton,
    kind: MouseEventKind,
    col: u16,
    row: u16,
    mods: Mods,
) -> Vec<u8> {
    let mut cb: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if mods.shift {
        cb |= 4;
    }
    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }
    if matches!(kind, MouseEventKind::Drag | MouseEventKind::Move) {
        cb |= 32;
    }
    let trailer = if matches!(kind, MouseEventKind::Release) {
        'm'
    } else {
        'M'
    };
    format!("\x1b[<{};{};{}{}", cb, col + 1, row + 1, trailer).into_bytes()
}

/// Legacy X10 / normal-tracking mouse encoding (`CSI M Cb Cx Cy`, each
/// value offset by 32). Used when the application turned on mouse
/// reporting without DEC 1006. Coordinates past 223 can't be expressed
/// and are clamped.
pub fn mouse_to_bytes_x10(
    button: MouseButton,
    kind: MouseEventKind,
    col: u16,
    row: u16,
    mods: Mods,
) -> Vec<u8> {
    let mut cb: u8 = match (kind, button) {
        // Release is button 3 in this encoding; the button is not reported.
        (MouseEventKind::Release, _) => 3,
        (_, MouseButton::Left) => 0,
        (_, MouseButton::Middle) => 1,
        (_, MouseButton::Right) => 2,
        (_, MouseButton::WheelUp) => 64,
        (_, MouseButton::WheelDown) => 65,
    };
    if mods.shift {
        cb |= 4;
    }
    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }
    if matches!(kind, MouseEventKind::Drag | MouseEventKind::Move) {
        cb |= 32;
    }
    let cx = (col.saturating_add(1)).min(223) as u8;
    let cy = (row.saturating_add(1)).min(223) as u8;
    vec![0x1b, b'[', b'M', 32 + cb, 32 + cx, 32 + cy]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x10_press_and_release() {
        let p = mouse_to_bytes_x10(
            MouseButton::Left,
            MouseEventKind::Press,
            0,
            0,
            Mods::default(),
        );
        assert_eq!(p, b"\x1b[M !!");
        let r = mouse_to_bytes_x10(
            MouseButton::Left,
            MouseEventKind::Release,
            4,
            9,
            Mods::default(),
        );
        assert_eq!(r, vec![0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 10]);
    }

    #[test]
    fn sgr_press_release_drag() {
        let p = mouse_to_bytes_sgr(
            MouseButton::Left,
            MouseEventKind::Press,
            2,
            3,
            Mods::default(),
        );
        assert_eq!(p, b"\x1b[<0;3;4M");
        let d = mouse_to_bytes_sgr(
            MouseButton::Left,
            MouseEventKind::Drag,
            2,
            4,
            Mods::default(),
        );
        assert_eq!(d, b"\x1b[<32;3;5M");
        let r = mouse_to_bytes_sgr(
            MouseButton::Left,
            MouseEventKind::Release,
            2,
            4,
            Mods::default(),
        );
        assert_eq!(r, b"\x1b[<0;3;5m");
        let m = mouse_to_bytes_sgr(MouseButton::Right, MouseEventKind::Press, 0, 0, CTRL);
        assert_eq!(m, b"\x1b[<18;1;1M");
    }

    const LEGACY: KeyEncoding = KeyEncoding {
        app_cursor: false,
        kitty_flags: 0,
        alt_space_escape: false,
    };
    const APP_CURSOR: KeyEncoding = KeyEncoding {
        app_cursor: true,
        kitty_flags: 0,
        alt_space_escape: false,
    };
    const KITTY1: KeyEncoding = KeyEncoding {
        app_cursor: false,
        kitty_flags: KeyEncoding::KITTY_DISAMBIGUATE,
        alt_space_escape: false,
    };
    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };
    const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: true,
    };

    fn k(key: Key, mods: Mods, enc: KeyEncoding) -> Vec<u8> {
        key_to_bytes(&key, mods, enc)
    }

    #[test]
    fn ctrl_c_emits_0x03() {
        assert_eq!(k(Key::Char('c'), CTRL, LEGACY), vec![0x03]);
    }

    #[test]
    fn arrows_legacy_and_app_cursor() {
        assert_eq!(k(Key::Up, Mods::default(), LEGACY), b"\x1b[A");
        assert_eq!(k(Key::Left, Mods::default(), LEGACY), b"\x1b[D");
        assert_eq!(k(Key::Up, Mods::default(), APP_CURSOR), b"\x1bOA");
        assert_eq!(k(Key::Home, Mods::default(), APP_CURSOR), b"\x1bOH");
        assert_eq!(k(Key::End, Mods::default(), LEGACY), b"\x1b[F");
    }

    #[test]
    fn modified_arrows_carry_xterm_param() {
        // Shift=2, Alt=3, Ctrl=5, Ctrl+Shift=6.
        assert_eq!(k(Key::Up, SHIFT, LEGACY), b"\x1b[1;2A");
        assert_eq!(k(Key::Left, ALT, LEGACY), b"\x1b[1;3D");
        assert_eq!(k(Key::Right, CTRL, LEGACY), b"\x1b[1;5C");
        assert_eq!(k(Key::Down, CTRL_SHIFT, LEGACY), b"\x1b[1;6B");
        // App-cursor mode is ignored once a modifier is present.
        assert_eq!(k(Key::Up, CTRL, APP_CURSOR), b"\x1b[1;5A");
    }

    #[test]
    fn tilde_keys_with_and_without_mods() {
        assert_eq!(k(Key::Delete, Mods::default(), LEGACY), b"\x1b[3~");
        assert_eq!(k(Key::Delete, SHIFT, LEGACY), b"\x1b[3;2~");
        assert_eq!(k(Key::PageUp, CTRL, LEGACY), b"\x1b[5;5~");
        assert_eq!(k(Key::F(5), Mods::default(), LEGACY), b"\x1b[15~");
        assert_eq!(k(Key::F(12), ALT, LEGACY), b"\x1b[24;3~");
        assert_eq!(k(Key::F(13), Mods::default(), LEGACY), b"\x1b[25~");
    }

    #[test]
    fn f1_to_f4_are_ss3_unless_modified() {
        assert_eq!(k(Key::F(1), Mods::default(), LEGACY), b"\x1bOP");
        assert_eq!(k(Key::F(4), SHIFT, LEGACY), b"\x1b[1;2S");
    }

    #[test]
    fn alt_prefixes_esc_on_text_keys() {
        assert_eq!(k(Key::Char('b'), ALT, LEGACY), b"\x1bb");
        assert_eq!(k(Key::Enter, ALT, LEGACY), b"\x1b\r");
        assert_eq!(k(Key::Backspace, ALT, LEGACY), b"\x1b\x7f");
    }

    #[test]
    fn ctrl_backspace_is_bs() {
        assert_eq!(k(Key::Backspace, CTRL, LEGACY), vec![0x08]);
    }

    #[test]
    fn kitty_disambiguate_escape_and_modified_keys() {
        assert_eq!(k(Key::Escape, Mods::default(), KITTY1), b"\x1b[27u");
        assert_eq!(k(Key::Escape, ALT, KITTY1), b"\x1b[27;3u");
        assert_eq!(k(Key::Char('c'), CTRL, KITTY1), b"\x1b[99;5u");
        assert_eq!(k(Key::Char('A'), CTRL_SHIFT, KITTY1), b"\x1b[97;6u");
        assert_eq!(k(Key::Char('b'), ALT, KITTY1), b"\x1b[98;3u");
        assert_eq!(k(Key::Char(' '), CTRL, KITTY1), b"\x1b[32;5u");
        // Ctrl+i is no longer Tab.
        assert_eq!(k(Key::Char('i'), CTRL, KITTY1), b"\x1b[105;5u");
        assert_eq!(k(Key::Tab, Mods::default(), KITTY1), b"\t");
    }

    #[test]
    fn kitty_keeps_plain_text_and_unmodified_enter_tab_backspace() {
        assert_eq!(k(Key::Char('a'), Mods::default(), KITTY1), b"a");
        assert_eq!(k(Key::Char('A'), SHIFT, KITTY1), b"A");
        assert_eq!(k(Key::Enter, Mods::default(), KITTY1), b"\r");
        assert_eq!(k(Key::Backspace, Mods::default(), KITTY1), b"\x7f");
        // …but modified versions become CSI u.
        assert_eq!(k(Key::Enter, SHIFT, KITTY1), b"\x1b[13;2u");
        assert_eq!(k(Key::Enter, CTRL, KITTY1), b"\x1b[13;5u");
        assert_eq!(k(Key::BackTab, Mods::default(), KITTY1), b"\x1b[9;2u");
        assert_eq!(k(Key::Backspace, CTRL, KITTY1), b"\x1b[127;5u");
    }

    #[test]
    fn kitty_never_uses_ss3_arrows() {
        let enc = KeyEncoding {
            app_cursor: true,
            kitty_flags: 1,
            alt_space_escape: false,
        };
        assert_eq!(k(Key::Up, Mods::default(), enc), b"\x1b[A");
        assert_eq!(k(Key::Up, CTRL, enc), b"\x1b[1;5A");
    }

    const ALT_SHIFT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: true,
    };
    const CTRL_ALT: Mods = Mods {
        ctrl: true,
        alt: true,
        shift: false,
    };
    const ESC_SPACE: KeyEncoding = KeyEncoding {
        app_cursor: false,
        kitty_flags: 0,
        alt_space_escape: true,
    };

    /// Space with every modifier, legacy encoding. xterm sends `ESC SP`
    /// for Alt+Space; Ply sends a plain space unless `option_space =
    /// "escape"`, because zsh's emacs keymap binds `ESC SP` to
    /// expand-history (nothing is inserted) and a window manager whose
    /// leader is Option leaves Option down while Space is typed. Ctrl
    /// combinations are xterm's: Ctrl+Space is NUL, Ctrl+Alt+Space
    /// `ESC NUL`.
    #[test]
    fn space_with_each_modifier_legacy() {
        assert_eq!(k(Key::Char(' '), Mods::default(), LEGACY), b" ");
        assert_eq!(k(Key::Char(' '), SHIFT, LEGACY), b" ");
        assert_eq!(k(Key::Char(' '), CTRL, LEGACY), b"\0");
        assert_eq!(k(Key::Char(' '), CTRL_SHIFT, LEGACY), b"\0");
        assert_eq!(k(Key::Char(' '), ALT, LEGACY), b" ");
        assert_eq!(k(Key::Char(' '), ALT_SHIFT, LEGACY), b" ");
        assert_eq!(k(Key::Char(' '), CTRL_ALT, LEGACY), b"\x1b\0");
        // The setting restores xterm's `ESC SP`; nothing else changes.
        assert_eq!(k(Key::Char(' '), ALT, ESC_SPACE), b"\x1b ");
        assert_eq!(k(Key::Char(' '), ALT_SHIFT, ESC_SPACE), b"\x1b ");
        assert_eq!(k(Key::Char(' '), Mods::default(), ESC_SPACE), b" ");
        assert_eq!(k(Key::Char(' '), CTRL, ESC_SPACE), b"\0");
        // Other Option combinations keep their ESC prefix either way.
        assert_eq!(k(Key::Char('b'), ALT, LEGACY), b"\x1bb");
        assert_eq!(k(Key::Char('.'), ALT, LEGACY), b"\x1b.");
    }

    /// With the kitty protocol on, a modified Space is `CSI 32 ; m u`
    /// whatever `option_space` says: the program asked for every key.
    #[test]
    fn space_with_each_modifier_kitty() {
        assert_eq!(k(Key::Char(' '), Mods::default(), KITTY1), b" ");
        assert_eq!(k(Key::Char(' '), SHIFT, KITTY1), b" ");
        assert_eq!(k(Key::Char(' '), ALT, KITTY1), b"\x1b[32;3u");
        assert_eq!(k(Key::Char(' '), ALT_SHIFT, KITTY1), b"\x1b[32;4u");
        assert_eq!(k(Key::Char(' '), CTRL, KITTY1), b"\x1b[32;5u");
        assert_eq!(k(Key::Char(' '), CTRL_ALT, KITTY1), b"\x1b[32;7u");
        let kitty_esc = KeyEncoding {
            alt_space_escape: true,
            ..KITTY1
        };
        assert_eq!(k(Key::Char(' '), ALT, kitty_esc), b"\x1b[32;3u");
    }

    #[test]
    fn escaped_bytes_read_as_a_person_would() {
        assert_eq!(escape_bytes(b"\x1b "), "ESC SP");
        assert_eq!(escape_bytes(b"\0"), "NUL");
        assert_eq!(escape_bytes(b"\x1b[32;3u"), "CSI 32;3u");
        assert_eq!(escape_bytes(b"\x1bOA"), "SS3 A");
        assert_eq!(escape_bytes(b"\x1b\x1b"), "ESC ESC");
        assert_eq!(escape_bytes(b"\x03"), "^C");
        assert_eq!(escape_bytes(b"\r"), "CR");
        assert_eq!(escape_bytes(b"\x7f"), "DEL");
        assert_eq!(escape_bytes(b"rm"), "r m");
        assert_eq!(escape_bytes("å".as_bytes()), "å (c3 a5)");
        assert_eq!(escape_bytes(&[0xff]), "0xff");
    }

    #[test]
    fn encoding_in_words() {
        assert_eq!(LEGACY.describe(), "legacy");
        assert_eq!(APP_CURSOR.describe(), "legacy, application cursor keys");
        assert_eq!(KITTY1.describe(), "kitty flags 1");
        assert_eq!(ESC_SPACE.describe(), "legacy, option_space = escape");
    }

    #[test]
    fn sgr_wheel_up_at_origin() {
        let bytes = mouse_to_bytes_sgr(
            MouseButton::WheelUp,
            MouseEventKind::Press,
            0,
            0,
            Mods::default(),
        );
        assert_eq!(bytes, b"\x1b[<64;1;1M");
    }

    #[test]
    fn sgr_wheel_down_with_shift() {
        let bytes = mouse_to_bytes_sgr(MouseButton::WheelDown, MouseEventKind::Press, 4, 9, SHIFT);
        assert_eq!(bytes, b"\x1b[<69;5;10M");
    }
}
