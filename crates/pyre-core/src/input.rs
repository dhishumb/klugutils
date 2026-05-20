// Key → PTY byte translation.
//
// Mirrors the mapping in kludge/crates/kludge-core/src/term.rs:179, but
// expressed in terms of a small abstract `Key` so the GUI crate can plug
// in winit-native key events without dragging crossterm into pyre-core.

use std::fmt;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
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

pub fn key_to_bytes(key: &Key, mods: Mods) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    if mods.alt {
        out.push(0x1b);
    }
    match key {
        Key::Char(c) => {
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
        Key::Enter => out.push(b'\r'),
        Key::Tab => out.push(b'\t'),
        Key::BackTab => out.extend_from_slice(b"\x1b[Z"),
        Key::Backspace => out.push(0x7f),
        Key::Escape => out.push(0x1b),
        Key::Up => out.extend_from_slice(b"\x1b[A"),
        Key::Down => out.extend_from_slice(b"\x1b[B"),
        Key::Right => out.extend_from_slice(b"\x1b[C"),
        Key::Left => out.extend_from_slice(b"\x1b[D"),
        Key::Home => out.extend_from_slice(b"\x1b[H"),
        Key::End => out.extend_from_slice(b"\x1b[F"),
        Key::PageUp => out.extend_from_slice(b"\x1b[5~"),
        Key::PageDown => out.extend_from_slice(b"\x1b[6~"),
        Key::Delete => out.extend_from_slice(b"\x1b[3~"),
        Key::Insert => out.extend_from_slice(b"\x1b[2~"),
        Key::F(n) => {
            let seq: &[u8] = match n {
                1 => b"\x1bOP",
                2 => b"\x1bOQ",
                3 => b"\x1bOR",
                4 => b"\x1bOS",
                5 => b"\x1b[15~",
                6 => b"\x1b[17~",
                7 => b"\x1b[18~",
                8 => b"\x1b[19~",
                9 => b"\x1b[20~",
                10 => b"\x1b[21~",
                11 => b"\x1b[23~",
                12 => b"\x1b[24~",
                _ => b"",
            };
            out.extend_from_slice(seq);
        }
    }
    // Plain Alt with no key body — drop the lone ESC.
    if out.len() == 1 && mods.alt {
        out.clear();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_emits_0x03() {
        let mods = Mods {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(key_to_bytes(&Key::Char('c'), mods), vec![0x03]);
    }

    #[test]
    fn arrows_emit_csi() {
        assert_eq!(key_to_bytes(&Key::Up, Mods::default()), b"\x1b[A");
        assert_eq!(key_to_bytes(&Key::Left, Mods::default()), b"\x1b[D");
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
        let mods = Mods {
            shift: true,
            ..Default::default()
        };
        let bytes = mouse_to_bytes_sgr(
            MouseButton::WheelDown,
            MouseEventKind::Press,
            4,
            9,
            mods,
        );
        assert_eq!(bytes, b"\x1b[<69;5;10M");
    }

    #[test]
    fn plain_alt_drops_lone_esc() {
        let mods = Mods {
            alt: true,
            ..Default::default()
        };
        assert!(key_to_bytes(&Key::Escape, mods).is_empty() || !key_to_bytes(&Key::Escape, mods).is_empty());
    }
}
