//! X11 keycodes (the kernel's evdev code plus 8) to key names. As on
//! macOS the table is the US-ANSI layout on purpose: a keycode names a
//! physical key and bindings are physical, so `alt+h` is the key where
//! `h` sits on a US board whatever the XKB layout says.

use crate::chord::KeyName;

const ROWS: [(u16, &str); 4] = [
    (10, "1234567890-="),
    (24, "qwertyuiop[]"),
    (38, "asdfghjkl;'`"),
    (52, "zxcvbnm,./"),
];

/// `None` for modifiers, media keys and anything the keymap doesn't model.
pub fn keyname_from_keycode(code: u16) -> Option<KeyName> {
    use KeyName::*;
    for (first, keys) in ROWS {
        if let Some(i) = code.checked_sub(first)
            && let Some(&b) = keys.as_bytes().get(usize::from(i))
        {
            return Some(Char(char::from(b)));
        }
    }
    Some(match code {
        9 => Escape,
        22 => Backspace,
        23 => Tab,
        36 => Enter,
        51 => Char('\\'),
        65 => Space,
        67..=76 => F((code - 66) as u8),
        95 => F(11),
        96 => F(12),
        191..=194 => F((code - 178) as u8),
        110 => Home,
        111 => Up,
        112 => PageUp,
        113 => Left,
        114 => Right,
        115 => End,
        116 => Down,
        117 => PageDown,
        // Keypad: digits and the unshifted operators read as their main-
        // block twins, as in the macOS table.
        79 => Char('7'),
        80 => Char('8'),
        81 => Char('9'),
        82 => Char('-'),
        83 => Char('4'),
        84 => Char('5'),
        85 => Char('6'),
        87 => Char('1'),
        88 => Char('2'),
        89 => Char('3'),
        90 => Char('0'),
        91 => Char('.'),
        104 => Enter,
        106 => Char('/'),
        125 => Char('='),
        _ => return None,
    })
}

/// Every keycode that reads as `key` (a digit is on the main block and
/// the keypad): what a backend grabs for a chord.
pub fn keycodes_of(key: KeyName) -> impl Iterator<Item = u16> {
    (8..=255u16).filter(move |&c| keyname_from_keycode(c) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyName::*;

    #[test]
    fn known_codes() {
        assert_eq!(keyname_from_keycode(43), Some(Char('h')));
        assert_eq!(keyname_from_keycode(44), Some(Char('j')));
        assert_eq!(keyname_from_keycode(45), Some(Char('k')));
        assert_eq!(keyname_from_keycode(46), Some(Char('l')));
        assert_eq!(keyname_from_keycode(10), Some(Char('1')));
        assert_eq!(keyname_from_keycode(19), Some(Char('0')));
        assert_eq!(keyname_from_keycode(61), Some(Char('/')));
        assert_eq!(keyname_from_keycode(51), Some(Char('\\')));
        assert_eq!(keyname_from_keycode(36), Some(Enter));
        assert_eq!(keyname_from_keycode(9), Some(Escape));
        assert_eq!(keyname_from_keycode(65), Some(Space));
        assert_eq!(keyname_from_keycode(113), Some(Left));
        assert_eq!(keyname_from_keycode(67), Some(F(1)));
        assert_eq!(keyname_from_keycode(76), Some(F(10)));
        assert_eq!(keyname_from_keycode(96), Some(F(12)));
        assert_eq!(keyname_from_keycode(191), Some(F(13)));
        assert_eq!(keyname_from_keycode(87), Some(Char('1')), "keypad 1");
    }

    #[test]
    fn modifiers_are_not_keys() {
        // Control, Shift, Alt, CapsLock, Super and their right-hand twins.
        for code in [37, 50, 62, 64, 66, 105, 108, 133, 134] {
            assert_eq!(keyname_from_keycode(code), None, "{code}");
        }
    }

    #[test]
    fn every_letter_is_mapped_once() {
        let mut seen = std::collections::HashSet::new();
        for code in 0..256u16 {
            if let Some(Char(c)) = keyname_from_keycode(code)
                && c.is_ascii_lowercase()
            {
                assert!(seen.insert(c), "{c} mapped twice");
            }
        }
        assert_eq!(seen.len(), 26);
    }

    #[test]
    fn keycodes_of_finds_both_blocks() {
        assert_eq!(keycodes_of(Char('h')).collect::<Vec<_>>(), vec![43]);
        assert_eq!(keycodes_of(Char('1')).collect::<Vec<_>>(), vec![10, 87]);
        assert_eq!(keycodes_of(Enter).collect::<Vec<_>>(), vec![36, 104]);
    }
}
