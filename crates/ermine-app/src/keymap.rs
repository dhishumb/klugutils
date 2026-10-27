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

/// Core key event for a CEF RAWKEYDOWN/KEYDOWN/KEYUP event.
pub fn from_cef(ev: &CefKeyEvent) -> Option<KeyEvent> {
    let modifiers = cef_modifiers(ev.modifiers);
    let ch = printable(ev.character as u32).or_else(|| printable(ev.unmodified_character as u32));
    let (key, text) = match (vk_to_key(ev.windows_key_code), ch) {
        (Some(k), _) if k != Key::SPACE || ch.is_none() => (k, named_text(k)),
        (_, Some(c)) => (Key::from_char(c), c.to_string()),
        (Some(k), None) => (k, named_text(k)),
        (None, None) => return None,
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

/// egui events for a CEF key event, used when the web view holds keyboard focus but the
/// command line is active (Linux/X11). A consumed key-down yields no CHAR event from CEF, so
/// the text is synthesized here from the key-down itself.
pub fn cef_to_egui(ev: &CefKeyEvent) -> Vec<egui::Event> {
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

