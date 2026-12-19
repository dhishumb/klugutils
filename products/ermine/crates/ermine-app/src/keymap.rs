//! Conversions between the engine's / window system's key events and ermine-core's `KeyEvent`,
//! plus CEF -> egui for forwarding chrome input on platforms where the web view owns X focus.

use cef::KeyEvent as CefKeyEvent;
use ermine_core::keys::{Key, KeyEvent, Modifiers};
use winit::keyboard::{Key as WinitKey, KeyLocation, ModifiersState, NamedKey};

// CEF modifier flags (cef_event_flags_t).
const CEF_SHIFT: u32 = 1 << 1;
const CEF_CTRL: u32 = 1 << 2;
const CEF_ALT: u32 = 1 << 3;
const CEF_COMMAND: u32 = 1 << 7;
const CEF_KEYPAD: u32 = 1 << 9;

/// Windows virtual key codes CEF reports in `windows_key_code`, mapped to core keys.
const VK_TO_KEY: &[(i32, Key)] = &[
    (0x08, Key::BACKSPACE),
    (0x09, Key::TAB),
    (0x0d, Key::RETURN),
    (0x10, Key::SHIFT),
    (0x11, Key::CONTROL),
    (0x12, Key::ALT),
    (0x13, Key::PAUSE),
    (0x14, Key::CAPS_LOCK),
    (0x1b, Key::ESCAPE),
    (0x20, Key::SPACE),
    (0x21, Key::PAGE_UP),
    (0x22, Key::PAGE_DOWN),
    (0x23, Key::END),
    (0x24, Key::HOME),
    (0x25, Key::LEFT),
    (0x26, Key::UP),
    (0x27, Key::RIGHT),
    (0x28, Key::DOWN),
    (0x2c, Key::PRINT),
    (0x2d, Key::INSERT),
    (0x2e, Key::DELETE),
    (0x5b, Key::META),
    (0x5c, Key::META),
    (0x5d, Key::MENU),
    (0x90, Key::NUM_LOCK),
    (0x91, Key::SCROLL_LOCK),
    (0xa6, Key::BACK),
    (0xa7, Key::FORWARD),
    (0xa8, Key::REFRESH),
    (0xa9, Key::STOP),
    (0xaa, Key::SEARCH),
    (0xac, Key::HOME_PAGE),
    (0xad, Key::VOLUME_MUTE),
    (0xae, Key::VOLUME_DOWN),
    (0xaf, Key::VOLUME_UP),
    (0xb0, Key::MEDIA_NEXT),
    (0xb1, Key::MEDIA_PREVIOUS),
    (0xb2, Key::MEDIA_STOP),
    (0xb3, Key::MEDIA_PLAY),
];

fn vk_to_key(vk: i32) -> Option<Key> {
    if (0x70..=0x87).contains(&vk) {
        return Some(Key(Key::F1.0 + (vk - 0x70) as u32));
    }
    VK_TO_KEY.iter().find(|(v, _)| *v == vk).map(|(_, k)| *k)
}

fn cef_modifiers(flags: u32) -> Modifiers {
    let mut m = Modifiers::NONE;
    if flags & CEF_SHIFT != 0 {
        m |= Modifiers::SHIFT;
    }
    if flags & CEF_CTRL != 0 {
        m |= Modifiers::CTRL;
    }
    if flags & CEF_ALT != 0 {
        m |= Modifiers::ALT;
    }
    if flags & CEF_COMMAND != 0 {
        m |= Modifiers::META;
    }
    if flags & CEF_KEYPAD != 0 {
        m |= Modifiers::KEYPAD;
    }
    m
}

fn printable(c: u32) -> Option<char> {
    char::from_u32(c).filter(|c| !c.is_control() && *c != '\0')
}

/// The character of a letter, digit or punctuation key from its Windows virtual key code,
/// on a US layout (`shift`: the shifted symbol, `?` for `/`). Only for an event that
/// carries no character: on X11 CEF reports none for Ctrl+Alt+key (Chromium treats
/// Ctrl+Alt as AltGr and finds no character), so without this the Linux pane chords
/// (`<Ctrl-Alt-d>`, 3.6.0) never reached the key parser (seen on megabox with xdotool).
fn vk_char(vk: i32, shift: bool) -> Option<char> {
    const DIGITS_SHIFTED: &[u8; 10] = b")!@#$%^&*(";
    let pair = match vk {
        0x30..=0x39 => {
            let d = (vk - 0x30) as usize;
            ((b'0' + d as u8) as char, DIGITS_SHIFTED[d] as char)
        }
        0x41..=0x5a => {
            let c = (vk as u8 as char).to_ascii_lowercase();
            (c, c.to_ascii_uppercase())
        }
        0xba => (';', ':'),
        0xbb => ('=', '+'),
        0xbc => (',', '<'),
        0xbd => ('-', '_'),
        0xbe => ('.', '>'),
        0xbf => ('/', '?'),
        0xc0 => ('`', '~'),
        0xdb => ('[', '{'),
        0xdc => ('\\', '|'),
        0xdd => (']', '}'),
        0xde => ('\'', '"'),
        _ => return None,
    };
    Some(if shift { pair.1 } else { pair.0 })
}

/// Core key event for a CEF RAWKEYDOWN/KEYDOWN/KEYUP event.
pub fn from_cef(ev: &CefKeyEvent) -> Option<KeyEvent> {
    let modifiers = cef_modifiers(ev.modifiers);
    let ch = printable(ev.character as u32).or_else(|| printable(ev.unmodified_character as u32));
    let (key, text) = match (vk_to_key(ev.windows_key_code), ch) {
        (Some(k), _) if k != Key::SPACE || ch.is_none() => (k, named_text(k)),
        (_, Some(c)) => (Key::from_char(c), c.to_string()),
        (Some(k), None) => (k, named_text(k)),
        // No character (Ctrl+Alt on X11): the key from its code, and no text to type.
        (None, None) => {
            let c = vk_char(ev.windows_key_code, modifiers.contains(Modifiers::SHIFT))?;
            (Key::from_char(c), String::new())
        }
    };
    let key = if key == Key::RETURN && modifiers.contains(Modifiers::KEYPAD) {
        Key::ENTER
    } else {
        key
    };
    Some(KeyEvent::new(key, modifiers, text))
}

fn named_text(k: Key) -> String {
    match k {
        Key::SPACE => " ".into(),
        Key::TAB => "\t".into(),
        Key::BACKSPACE => "\u{8}".into(),
        Key::RETURN | Key::ENTER => "\r".into(),
        Key::ESCAPE => "\u{1b}".into(),
        _ => String::new(),
    }
}

/// Core key event for a winit key press (chrome input path).
pub fn from_winit(ev: &winit::event::KeyEvent, mods: ModifiersState) -> Option<KeyEvent> {
    let mut modifiers = Modifiers::NONE;
    if mods.shift_key() {
        modifiers |= Modifiers::SHIFT;
    }
    if mods.control_key() {
        modifiers |= Modifiers::CTRL;
    }
    if mods.alt_key() {
        modifiers |= Modifiers::ALT;
    }
    if mods.super_key() {
        modifiers |= Modifiers::META;
    }
    if ev.location == KeyLocation::Numpad {
        modifiers |= Modifiers::KEYPAD;
    }
    let text = ev.text.as_ref().map(|t| t.to_string()).unwrap_or_default();
    match &ev.logical_key {
        WinitKey::Character(s) => {
            let c = s.chars().next()?;
            Some(KeyEvent::new(
                Key::from_char(c),
                modifiers,
                if text.is_empty() { c.to_string() } else { text },
            ))
        }
        WinitKey::Named(named) => {
            let key = match named {
                NamedKey::Escape => Key::ESCAPE,
                NamedKey::Tab => Key::TAB,
                NamedKey::Backspace => Key::BACKSPACE,
                NamedKey::Enter => {
                    if ev.location == KeyLocation::Numpad {
                        Key::ENTER
                    } else {
                        Key::RETURN
                    }
                }
                NamedKey::Space => Key::SPACE,
                NamedKey::Insert => Key::INSERT,
                NamedKey::Delete => Key::DELETE,
                NamedKey::Home => Key::HOME,
                NamedKey::End => Key::END,
                NamedKey::PageUp => Key::PAGE_UP,
                NamedKey::PageDown => Key::PAGE_DOWN,
                NamedKey::ArrowLeft => Key::LEFT,
                NamedKey::ArrowUp => Key::UP,
                NamedKey::ArrowRight => Key::RIGHT,
                NamedKey::ArrowDown => Key::DOWN,
                NamedKey::Shift => Key::SHIFT,
                NamedKey::Control => Key::CONTROL,
                NamedKey::Alt => Key::ALT,
                NamedKey::AltGraph => Key::ALT_GR,
                NamedKey::Super | NamedKey::Meta => Key::META,
                NamedKey::CapsLock => Key::CAPS_LOCK,
                NamedKey::NumLock => Key::NUM_LOCK,
                NamedKey::ScrollLock => Key::SCROLL_LOCK,
                NamedKey::Pause => Key::PAUSE,
                NamedKey::PrintScreen => Key::PRINT,
                NamedKey::ContextMenu => Key::MENU,
                NamedKey::F1 => Key::F1,
                NamedKey::F2 => Key::F2,
                NamedKey::F3 => Key::F3,
                NamedKey::F4 => Key::F4,
                NamedKey::F5 => Key::F5,
                NamedKey::F6 => Key::F6,
                NamedKey::F7 => Key::F7,
                NamedKey::F8 => Key::F8,
                NamedKey::F9 => Key::F9,
                NamedKey::F10 => Key::F10,
                NamedKey::F11 => Key::F11,
                NamedKey::F12 => Key::F12,
                _ => return None,
            };
            Some(KeyEvent::new(key, modifiers, named_text(key)))
        }
        _ => None,
    }
}

fn egui_modifiers(flags: u32) -> egui::Modifiers {
    let ctrl = flags & CEF_CTRL != 0;
    let cmd = flags & CEF_COMMAND != 0;
    egui::Modifiers {
        alt: flags & CEF_ALT != 0,
        ctrl,
        shift: flags & CEF_SHIFT != 0,
        mac_cmd: cfg!(target_os = "macos") && cmd,
        command: if cfg!(target_os = "macos") { cmd } else { ctrl },
    }
}

fn vk_to_egui(vk: i32) -> Option<egui::Key> {
    use egui::Key as K;
    Some(match vk {
        0x08 => K::Backspace,
        0x09 => K::Tab,
        0x0d => K::Enter,
        0x1b => K::Escape,
        0x20 => K::Space,
        0x21 => K::PageUp,
        0x22 => K::PageDown,
        0x23 => K::End,
        0x24 => K::Home,
        0x25 => K::ArrowLeft,
        0x26 => K::ArrowUp,
        0x27 => K::ArrowRight,
        0x28 => K::ArrowDown,
        0x2d => K::Insert,
        0x2e => K::Delete,
        0x30..=0x39 => egui::Key::from_name(&(vk as u8 as char).to_string())?,
        0x41..=0x5a => egui::Key::from_name(&(vk as u8 as char).to_string())?,
        0x70..=0x87 => egui::Key::from_name(&format!("F{}", vk - 0x70 + 1))?,
        _ => return None,
    })
}

/// Which X selection a paste reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// The clipboard (Ctrl+C / Ctrl+V).
    Clipboard,
    /// The primary selection (whatever text was last selected; middle click, Shift+Insert).
    Primary,
}

/// The edit commands a text field gives its keys on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Cut,
    Copy,
    Paste(Selection),
}

/// The edit command of a key-down for the command line and prompts while the web view has
/// the keyboard (Linux/X11): Ctrl+V and Ctrl+Shift+V paste the clipboard, Shift+Insert the
/// primary selection; Ctrl+C and Ctrl+Insert copy, Ctrl+X and Shift+Delete cut. egui gets
/// them as `Event::Paste`/`Copy`/`Cut`, which is what egui-winit makes of a key that
/// arrives through winit; a plain `Key` event with Ctrl did nothing, so up to 3.15.1 no
/// key pasted into `:open` on Linux. Never on macOS (`mac`), where the command line's keys
/// come through winit and ⌘V is egui-winit's. Only a key no binding took gets here.
fn edit_key(ev: &CefKeyEvent, mac: bool) -> Option<EditKey> {
    if mac || matches!(ev.type_, cef::KeyEventType::KEYUP | cef::KeyEventType::CHAR) {
        return None;
    }
    // Caps Lock, Num Lock, the keypad and mouse-button flags do not count.
    let mods = ev.modifiers & (CEF_SHIFT | CEF_CTRL | CEF_ALT | CEF_COMMAND);
    const CTRL_SHIFT: u32 = CEF_CTRL | CEF_SHIFT;
    Some(match (ev.windows_key_code, mods) {
        (0x56, CEF_CTRL | CTRL_SHIFT) => EditKey::Paste(Selection::Clipboard), // V
        (0x2d, CEF_SHIFT) => EditKey::Paste(Selection::Primary),               // Insert
        (0x43, CEF_CTRL) | (0x2d, CEF_CTRL) => EditKey::Copy,                  // C, Insert
        (0x58, CEF_CTRL) | (0x2e, CEF_SHIFT) => EditKey::Cut,                  // X, Delete
        _ => return None,
    })
}

/// Pasted text for a one-line field, as Chrome's address bar takes it: a run of
/// whitespace that holds a line break goes entirely, so a URL a terminal broke over lines
/// comes back whole and a paste never ends in a newline (the command line runs only on
/// Return, never on a pasted newline). Other text, spaces included, stays as it was: a
/// prompt may be taking a password.
pub fn paste_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let mut run_breaks = false;
    for c in text.chars() {
        if c.is_whitespace() {
            run.push(c);
            run_breaks |= matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{85}');
            continue;
        }
        if !run_breaks {
            out.push_str(&run);
        }
        run.clear();
        run_breaks = false;
        out.push(c);
    }
    if !run_breaks {
        out.push_str(&run);
    }
    out
}

/// egui events for a CEF key event, used when the web view holds keyboard focus but the
/// command line is active (Linux/X11). A consumed key-down yields no CHAR event from CEF, so
/// the text is synthesized here from the key-down itself. `paste` reads a selection for a
/// paste key (`edit_key`); its text never reaches a log.
pub fn cef_to_egui(
    ev: &CefKeyEvent,
    paste: impl FnOnce(Selection) -> Option<String>,
) -> Vec<egui::Event> {
    cef_to_egui_on(ev, cfg!(target_os = "macos"), paste)
}

fn cef_to_egui_on(
    ev: &CefKeyEvent,
    mac: bool,
    paste: impl FnOnce(Selection) -> Option<String>,
) -> Vec<egui::Event> {
    match edit_key(ev, mac) {
        Some(EditKey::Cut) => return vec![egui::Event::Cut],
        Some(EditKey::Copy) => return vec![egui::Event::Copy],
        Some(EditKey::Paste(sel)) => {
            return paste(sel)
                .map(|t| paste_text(&t))
                .filter(|t| !t.is_empty())
                .map(egui::Event::Paste)
                .into_iter()
                .collect();
        }
        None => {}
    }
    let modifiers = egui_modifiers(ev.modifiers);
    let mut out = Vec::new();
    match ev.type_ {
        cef::KeyEventType::CHAR => {}
        t => {
            let pressed = t != cef::KeyEventType::KEYUP;
            if let Some(key) = vk_to_egui(ev.windows_key_code) {
                out.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                });
            }
            // Control-modified chars are shortcuts (handled as Key events), not text.
            if pressed
                && !modifiers.ctrl
                && !modifiers.mac_cmd
                && let Some(c) =
                    printable(ev.character as u32).filter(|c| !matches!(c, '\r' | '\n' | '\t'))
            {
                out.push(egui::Event::Text(c.to_string()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cef(vk: i32, modifiers: u32, character: u16) -> CefKeyEvent {
        CefKeyEvent {
            type_: cef::KeyEventType::RAWKEYDOWN,
            modifiers,
            windows_key_code: vk,
            character,
            unmodified_character: character,
            ..Default::default()
        }
    }

    fn key(ev: &CefKeyEvent) -> Option<(Key, Modifiers)> {
        from_cef(ev).map(|k| (k.key, k.modifiers))
    }

    const CA: u32 = CEF_CTRL | CEF_ALT;
    const CTRL_ALT: Modifiers = Modifiers(Modifiers::CTRL.0 | Modifiers::ALT.0);

    /// X11 reports Ctrl+Alt+key with no character (3.6.0, megabox): the key comes from its
    /// code, so the Linux pane chords parse as their bindings say.
    #[test]
    fn ctrl_alt_without_a_character() {
        let shifted = CTRL_ALT | Modifiers::SHIFT;
        for (vk, flags, c, m) in [
            (0x44, CA, 'd', CTRL_ALT),
            (0x50, CA | CEF_SHIFT, 'P', shifted),
            (0x31, CA, '1', CTRL_ALT),
            (0xbc, CA, ',', CTRL_ALT),
            (0xdb, CA, '[', CTRL_ALT),
            // Shift+/ is `?`, Shift+; is `:` (the shifted symbol, as with a character).
            (0xbf, CA | CEF_SHIFT, '?', shifted),
            (0xba, CA | CEF_SHIFT, ':', shifted),
        ] {
            assert_eq!(
                key(&cef(vk, flags, 0)),
                Some((Key::from_char(c), m)),
                "{vk:#x}"
            );
        }
        // The key itself types nothing.
        assert_eq!(from_cef(&cef(0x44, CA, 0)).unwrap().text, "");
        // A key with neither a character nor a known code is still no event.
        assert!(from_cef(&cef(0xe5, CA, 0)).is_none());
    }

    /// Events that carry a character are read from it, as before.
    #[test]
    fn characters_win_over_codes() {
        let meta_d = from_cef(&cef(0x44, CEF_COMMAND, 'd' as u16)).unwrap();
        assert_eq!(
            (meta_d.key, meta_d.modifiers),
            (Key::from_char('d'), Modifiers::META)
        );
        assert_eq!(meta_d.text, "d");
        let j = from_cef(&cef(0x4a, CEF_SHIFT, 'J' as u16)).unwrap();
        assert_eq!((j.key, j.text.as_str()), (Key::from_char('J'), "J"));
    }

    fn egui_on(ev: &CefKeyEvent, mac: bool, clip: &str, primary: &str) -> Vec<egui::Event> {
        cef_to_egui_on(ev, mac, |sel| {
            Some(match sel {
                Selection::Clipboard => clip.to_string(),
                Selection::Primary => primary.to_string(),
            })
        })
    }

    fn paste(s: &str) -> Vec<egui::Event> {
        vec![egui::Event::Paste(s.into())]
    }

    /// Linux: the command line's paste keys paste (3.15.1 sent Ctrl+V as a bare `Key`
    /// event, which egui's text field ignores, so `:open` took no paste on megabox).
    #[test]
    fn linux_paste_keys() {
        let ctrl_v = cef(0x56, CEF_CTRL, 0x16);
        assert_eq!(
            egui_on(&ctrl_v, false, "https://a.example/x", "p"),
            paste("https://a.example/x")
        );
        let ctrl_shift_v = cef(0x56, CEF_CTRL | CEF_SHIFT, 0x16);
        assert_eq!(egui_on(&ctrl_shift_v, false, "c", "p"), paste("c"));
        let shift_ins = cef(0x2d, CEF_SHIFT, 0);
        assert_eq!(egui_on(&shift_ins, false, "c", "p"), paste("p"));
        // Caps Lock and Num Lock (bits 0 and 8) do not stop it.
        let locks = cef(0x56, CEF_CTRL | 1 | 1 << 8, 0x16);
        assert_eq!(egui_on(&locks, false, "c", "p"), paste("c"));
        // Ctrl+C / Ctrl+Insert copy, Ctrl+X / Shift+Delete cut (the shell checks bindings
        // first: `<Ctrl-C>` stays completion-item-yank in command mode).
        for (vk, flags, want) in [
            (0x43, CEF_CTRL, egui::Event::Copy),
            (0x2d, CEF_CTRL, egui::Event::Copy),
            (0x58, CEF_CTRL, egui::Event::Cut),
            (0x2e, CEF_SHIFT, egui::Event::Cut),
        ] {
            assert_eq!(
                egui_on(&cef(vk, flags, 0), false, "c", "p"),
                vec![want],
                "{vk:#x}"
            );
        }
    }

    /// Nothing to paste (an empty or unreadable selection) inserts nothing; the release of a
    /// paste key reads nothing.
    #[test]
    fn paste_nothing() {
        let ctrl_v = cef(0x56, CEF_CTRL, 0x16);
        assert!(egui_on(&ctrl_v, false, "", "").is_empty());
        assert!(cef_to_egui_on(&ctrl_v, false, |_| None).is_empty());
        assert!(egui_on(&ctrl_v, false, "\n", "").is_empty());
        let up = CefKeyEvent {
            type_: cef::KeyEventType::KEYUP,
            ..ctrl_v
        };
        let read = std::cell::Cell::new(false);
        let events = cef_to_egui_on(&up, false, |_| {
            read.set(true);
            None
        });
        assert!(!read.get());
        assert!(!events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
    }

    /// Other chords and plain keys are what they were: Alt+V, Ctrl+Alt+V, Ctrl+Shift+Insert
    /// are no paste; a plain `v` types `v`.
    #[test]
    fn not_edit_keys() {
        for (vk, flags) in [
            (0x56, CEF_ALT),
            (0x56, CEF_CTRL | CEF_ALT),
            (0x2d, CEF_CTRL | CEF_SHIFT),
            (0x2d, 0),
            (0x2e, 0),
            (0x56, CEF_SHIFT),
        ] {
            assert_eq!(
                edit_key(&cef(vk, flags, 0), false),
                None,
                "{vk:#x} {flags:#x}"
            );
        }
        assert_eq!(
            egui_on(&cef(0x56, 0, 'v' as u16), false, "c", "p")
                .into_iter()
                .filter(|e| matches!(e, egui::Event::Text(_)))
                .collect::<Vec<_>>(),
            vec![egui::Event::Text("v".into())]
        );
    }

    /// macOS is unchanged: its command line's keys come through winit, and a CEF event
    /// with Ctrl+V is a `Key` event as before, never a paste.
    #[test]
    fn mac_unchanged() {
        let ctrl_v = cef(0x56, CEF_CTRL, 0x16);
        let events = egui_on(&ctrl_v, true, "c", "p");
        assert!(!events.iter().any(|e| matches!(
            e,
            egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut
        )));
        assert!(matches!(
            events[0],
            egui::Event::Key {
                key: egui::Key::V,
                ..
            }
        ));
        assert_eq!(edit_key(&cef(0x2d, CEF_SHIFT, 0), true), None);
    }

    /// A paste has no line break left: one that would end the line goes, a URL broken over
    /// lines comes back whole, spaces stay (a password prompt).
    #[test]
    fn paste_text_drops_line_breaks() {
        assert_eq!(
            paste_text("https://a.example/x?y=1\n"),
            "https://a.example/x?y=1"
        );
        assert_eq!(
            paste_text("https://a.example/x?\r\n  y=1&z=2\n"),
            "https://a.example/x?y=1&z=2"
        );
        assert_eq!(paste_text("\n\nopen x\n"), "open x");
        assert_eq!(paste_text("a  b\tc "), "a  b\tc ");
        assert_eq!(paste_text(" pass word "), " pass word ");
        assert_eq!(paste_text("one\u{2028}two"), "onetwo");
        assert_eq!(paste_text("\r\n"), "");
    }

    #[test]
    fn vk_chars() {
        assert_eq!(vk_char(0x30, false), Some('0'));
        assert_eq!(vk_char(0x30, true), Some(')'));
        assert_eq!(vk_char(0x39, true), Some('('));
        assert_eq!(vk_char(0x41, false), Some('a'));
        assert_eq!(vk_char(0x5a, true), Some('Z'));
        assert_eq!(vk_char(0xdd, false), Some(']'));
        assert_eq!(vk_char(0xde, true), Some('"'));
        assert_eq!(vk_char(0x20, false), None);
    }
}
