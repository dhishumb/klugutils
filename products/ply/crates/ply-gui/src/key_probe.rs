// `probe keys`: the next few keys are described in the notice band
// instead of being sent to the pane — the key, the modifiers Ply saw,
// the bytes it would send and the encoding in effect. For "I typed X and
// the shell got something else": it answers what left the window
// without relaunching with `PLY_DUMP_PTY`.
//
// Nothing here is logged or kept past the band's last few lines: the
// probe is for keys the user presses on purpose, and it ends on Esc,
// after `MAX_KEYS`, or after `IDLE` without a key, so typing that was
// meant for the shell can't end up in it for long.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ply_core::input::{KeyEncoding, escape_bytes};
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};

/// The probe ends after this long without a key.
pub const IDLE: Duration = Duration::from_secs(15);
/// …or after this many keys.
pub const MAX_KEYS: usize = 12;
/// Keys the band shows at once, newest first.
const SHOWN: usize = 3;

pub struct KeyProbe {
    last_key: Instant,
    keys: usize,
    lines: VecDeque<String>,
}

/// What became of one key, for `KeyProbe::line`.
pub enum Outcome {
    /// Ply's own binding (a ⌘ chord, a group key): nothing reaches the pane.
    Binding(String),
    /// The pane would get these bytes.
    Bytes(Vec<u8>),
    /// A key that sends nothing (a dead key, a media key).
    Nothing,
}

impl KeyProbe {
    pub fn new(now: Instant) -> Self {
        Self {
            last_key: now,
            keys: 0,
            lines: VecDeque::new(),
        }
    }

    /// When the probe ends unless another key comes.
    pub fn deadline(&self) -> Instant {
        self.last_key + IDLE
    }

    /// Record one key; true once the probe has seen its last one.
    pub fn record(&mut self, now: Instant, line: String) -> bool {
        self.last_key = now;
        self.keys += 1;
        self.lines.push_front(line);
        self.lines.truncate(SHOWN);
        self.keys >= MAX_KEYS
    }

    /// The band: how to leave, then the newest keys.
    pub fn band(&self) -> String {
        let mut s = format!(
            "key probe, nothing is sent (Esc ends, {} left): ",
            MAX_KEYS.saturating_sub(self.keys)
        );
        if self.lines.is_empty() {
            s.push_str("press a key");
        } else {
            let v: Vec<&str> = self.lines.iter().map(String::as_str).collect();
            s.push_str(&v.join("   ·   "));
        }
        s
    }
}

/// `ctrl+alt+shift+cmd`, or `none`. `alt` is the Option key on macOS.
pub fn mods_word(mods: ModifiersState) -> String {
    let mut v = Vec::new();
    if mods.control_key() {
        v.push("ctrl");
    }
    if mods.alt_key() {
        v.push("alt");
    }
    if mods.shift_key() {
        v.push("shift");
    }
    if mods.super_key() {
        v.push("cmd");
    }
    if v.is_empty() {
        "none".into()
    } else {
        v.join("+")
    }
}

/// The key's name: `Space`, `a`, `Enter`, `Dead`.
pub fn key_word(key: &WKey) -> String {
    match key {
        WKey::Named(NamedKey::Space) => "Space".into(),
        WKey::Named(n) => format!("{n:?}"),
        WKey::Character(s) if s.as_str() == " " => "Space".into(),
        WKey::Character(s) => s.to_string(),
        WKey::Dead(_) => "Dead key".into(),
        WKey::Unidentified(_) => "Unidentified".into(),
    }
}

/// One key on the band: `Space [alt] -> SP (legacy)`. `key` is the key
/// as Ply encodes it (the bare key with Option held), `mods` what Ply
/// believed was held when it arrived.
pub fn line(key: &WKey, mods: ModifiersState, outcome: &Outcome, enc: KeyEncoding) -> String {
    let what = match outcome {
        Outcome::Binding(label) => format!("Ply's {label}, not sent"),
        Outcome::Bytes(b) => escape_bytes(b),
        Outcome::Nothing => "nothing".into(),
    };
    format!(
        "{} [{}] -> {what} ({})",
        key_word(key),
        mods_word(mods),
        enc.describe()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_map::translate_logical;

    fn probe_line(key: WKey, mods: ModifiersState, enc: KeyEncoding) -> String {
        let out = match translate_logical(&key, mods, enc) {
            Some(b) => Outcome::Bytes(b),
            None => Outcome::Nothing,
        };
        line(&key, mods, &out, enc)
    }

    /// What the probe says for Space with Option held is what typing
    /// sends, in each encoding.
    #[test]
    fn option_space_in_each_encoding() {
        let space = || WKey::Named(NamedKey::Space);
        let legacy = KeyEncoding::default();
        assert_eq!(
            probe_line(space(), ModifiersState::ALT, legacy),
            "Space [alt] -> SP (legacy)"
        );
        let escape = KeyEncoding {
            alt_space_escape: true,
            ..legacy
        };
        assert_eq!(
            probe_line(space(), ModifiersState::ALT, escape),
            "Space [alt] -> ESC SP (legacy, option_space = escape)"
        );
        let kitty = KeyEncoding {
            kitty_flags: KeyEncoding::KITTY_DISAMBIGUATE,
            ..legacy
        };
        assert_eq!(
            probe_line(space(), ModifiersState::ALT, kitty),
            "Space [alt] -> CSI 32;3u (kitty flags 1)"
        );
        assert_eq!(
            probe_line(space(), ModifiersState::CONTROL, legacy),
            "Space [ctrl] -> NUL (legacy)"
        );
        assert_eq!(
            probe_line(space(), ModifiersState::SHIFT, legacy),
            "Space [shift] -> SP (legacy)"
        );
        assert_eq!(
            probe_line(space(), ModifiersState::empty(), legacy),
            "Space [none] -> SP (legacy)"
        );
    }

    #[test]
    fn bindings_and_silent_keys_say_so() {
        let enc = KeyEncoding::default();
        let k = WKey::Character("t".into());
        let l = line(
            &k,
            ModifiersState::SUPER,
            &Outcome::Binding("new tab".into()),
            enc,
        );
        assert_eq!(l, "t [cmd] -> Ply's new tab, not sent (legacy)");
        let l = line(
            &WKey::Named(NamedKey::Alt),
            ModifiersState::ALT,
            &Outcome::Nothing,
            enc,
        );
        assert_eq!(l, "Alt [alt] -> nothing (legacy)");
    }

    /// The band keeps the newest few keys only, and the probe ends by
    /// itself after `MAX_KEYS`.
    #[test]
    fn the_band_keeps_a_few_and_the_probe_ends() {
        let t0 = Instant::now();
        let mut p = KeyProbe::new(t0);
        assert!(p.band().ends_with("press a key"));
        for i in 0..MAX_KEYS - 1 {
            assert!(!p.record(t0, format!("k{i}")));
        }
        let band = p.band();
        assert!(band.contains("k10") && band.contains("k8"));
        assert!(!band.contains("k7"), "only the newest {SHOWN}: {band}");
        assert!(p.record(t0, "last".into()), "the last key ends it");
        assert_eq!(p.deadline(), t0 + IDLE);
    }
}
