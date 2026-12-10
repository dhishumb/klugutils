use ply_core::input::{Key, KeyEncoding, Mods, key_to_bytes};
use winit::event::KeyEvent;
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

pub fn translate_key(event: &KeyEvent, mods: ModifiersState, enc: KeyEncoding) -> Option<Vec<u8>> {
    translate_logical(&logical_key(event, mods), mods, enc)
}

/// The key Ply encodes for `event`. When Alt (macOS Option) is held,
/// winit's `logical_key` reflects the OS-translated character — Option+1
/// becomes "¡", Option+a becomes "å", etc. Apps expecting Alt+N keybinds
/// (kludge's tab-switch, shell word-jumps) need the BARE key.
/// `key_without_modifiers()` returns the logical key as if no modifiers
/// were pressed.
pub fn logical_key(event: &KeyEvent, mods: ModifiersState) -> WKey {
    if mods.alt_key() {
        event.key_without_modifiers()
    } else {
        event.logical_key.clone()
    }
}

/// What a logical key and the held modifiers mean to the encoder; `None`
/// for keys that send nothing (a bare modifier, media keys).
pub fn key_and_mods(logical: &WKey, mods: ModifiersState) -> Option<(Key, Mods)> {
    let mut key = match logical {
        WKey::Named(named) => named_to_key(*named)?,
        WKey::Character(s) => Key::Char(s.chars().next()?),
        _ => return None,
    };
    // Shift+Tab → BackTab (`\e[Z`). winit gives us NamedKey::Tab + shift
    // modifier; the PTY needs the explicit CSI Z so fzf, readline, vim,
    // nvim etc. all see "previous field" instead of literal Tab.
    if matches!(key, Key::Tab) && mods.shift_key() {
        key = Key::BackTab;
    }
    let m = Mods {
        ctrl: mods.control_key(),
        alt: mods.alt_key(),
        shift: mods.shift_key(),
    };
    Some((key, m))
}

/// The bytes a logical key sends: `translate_key` past the winit event,
/// so the key probe and the tests use exactly what typing does.
pub fn translate_logical(
    logical: &WKey,
    mods: ModifiersState,
    enc: KeyEncoding,
) -> Option<Vec<u8>> {
    let (key, m) = key_and_mods(logical, mods)?;
    let bytes = key_to_bytes(&key, m, enc);
    if bytes.is_empty() { None } else { Some(bytes) }
}

fn named_to_key(named: NamedKey) -> Option<Key> {
    Some(match named {
        NamedKey::Enter => Key::Enter,
        NamedKey::Tab => Key::Tab,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Escape => Key::Escape,
        NamedKey::Space => Key::Char(' '),
        NamedKey::ArrowUp => Key::Up,
        NamedKey::ArrowDown => Key::Down,
        NamedKey::ArrowLeft => Key::Left,
        NamedKey::ArrowRight => Key::Right,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        NamedKey::Delete => Key::Delete,
        NamedKey::Insert => Key::Insert,
        NamedKey::F1 => Key::F(1),
        NamedKey::F2 => Key::F(2),
        NamedKey::F3 => Key::F(3),
        NamedKey::F4 => Key::F(4),
        NamedKey::F5 => Key::F(5),
        NamedKey::F6 => Key::F(6),
        NamedKey::F7 => Key::F(7),
        NamedKey::F8 => Key::F(8),
        NamedKey::F9 => Key::F(9),
        NamedKey::F10 => Key::F(10),
        NamedKey::F11 => Key::F(11),
        NamedKey::F12 => Key::F(12),
        NamedKey::F13 => Key::F(13),
        NamedKey::F14 => Key::F(14),
        NamedKey::F15 => Key::F(15),
        NamedKey::F16 => Key::F(16),
        NamedKey::F17 => Key::F(17),
        NamedKey::F18 => Key::F(18),
        NamedKey::F19 => Key::F(19),
        NamedKey::F20 => Key::F(20),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::SmolStr;

    fn send(logical: WKey, mods: ModifiersState, enc: KeyEncoding) -> Vec<u8> {
        translate_logical(&logical, mods, enc).unwrap_or_default()
    }

    fn space() -> WKey {
        WKey::Named(NamedKey::Space)
    }

    const ALT: ModifiersState = ModifiersState::ALT;
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    /// winit reports Space as `NamedKey::Space` (and, with Option held,
    /// `key_without_modifiers` can hand back `Character(" ")`): both are
    /// the space key, with every modifier.
    #[test]
    fn space_reaches_the_encoder_as_a_space_with_its_modifiers() {
        let legacy = KeyEncoding::default();
        let as_char = || WKey::Character(SmolStr::new(" "));
        for key in [space(), as_char()] {
            assert_eq!(send(key.clone(), ModifiersState::empty(), legacy), b" ");
            assert_eq!(send(key.clone(), SHIFT, legacy), b" ");
            assert_eq!(send(key.clone(), CTRL, legacy), b"\0");
            // Option+Space and Option+Shift+Space: a plain space by default.
            assert_eq!(send(key.clone(), ALT, legacy), b" ");
            assert_eq!(send(key.clone(), ALT | SHIFT, legacy), b" ");
            assert_eq!(send(key.clone(), ALT | CTRL, legacy), b"\x1b\0");
        }
        let escape = KeyEncoding {
            alt_space_escape: true,
            ..legacy
        };
        assert_eq!(send(space(), ALT, escape), b"\x1b ");
        let kitty = KeyEncoding {
            kitty_flags: KeyEncoding::KITTY_DISAMBIGUATE,
            ..legacy
        };
        assert_eq!(send(space(), ALT, kitty), b"\x1b[32;3u");
        assert_eq!(send(space(), CTRL, kitty), b"\x1b[32;5u");
        assert_eq!(send(space(), ModifiersState::empty(), kitty), b" ");
    }

    #[test]
    fn shift_tab_is_backtab_and_bare_modifiers_send_nothing() {
        let legacy = KeyEncoding::default();
        assert_eq!(send(WKey::Named(NamedKey::Tab), SHIFT, legacy), b"\x1b[Z");
        assert!(translate_logical(&WKey::Named(NamedKey::Alt), ALT, legacy).is_none());
    }
}
