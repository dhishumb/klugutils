use pyre_core::input::{Key, KeyEncoding, Mods, key_to_bytes};
use winit::event::KeyEvent;
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

pub fn translate_key(event: &KeyEvent, mods: ModifiersState, enc: KeyEncoding) -> Option<Vec<u8>> {
    // When Alt (macOS Option) is held, winit's `logical_key` reflects the
    // OS-translated character — Option+1 becomes "¡", Option+a becomes "å",
    // etc. Apps expecting Alt+N keybinds (kludge's tab-switch, shell word-
    // jumps) need the BARE key. `key_without_modifiers()` returns the
    // logical key as if no modifiers were pressed.
    let logical = if mods.alt_key() {
        event.key_without_modifiers()
    } else {
        event.logical_key.clone()
    };
    let mut key = match logical {
        WKey::Named(named) => named_to_key(named)?,
        WKey::Character(s) => {
            let c = s.chars().next()?;
            Key::Char(c)
        }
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
