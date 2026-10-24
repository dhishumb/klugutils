//! Colours shared by the shell and every widget.

use ratatui::style::Color;

/// The palette. `fg` / `bg` default to [`Color::Reset`] so the UI
/// inherits the terminal's own colours (and transparency); overlays are
/// the exception and get an opaque `overlay_bg` (see [`crate::tui::overlay`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Highlights: the active tab, hint keys, dialog borders.
    pub accent: Color,
    /// Secondary text: inactive tabs, log targets, borders.
    pub muted: Color,
    pub ok: Color,
    pub warn: Color,
    pub error: Color,
    pub fg: Color,
    pub bg: Color,
    /// Fill for popups; `None` keeps the terminal's default background.
    pub overlay_bg: Option<Color>,
    /// Background of the selected row / button: the one cursor on
    /// screen, so it has to stand out from any terminal background
    /// (a slate blue; muted text stays readable on it).
    pub selection: Color,
}

impl Default for Theme {
    /// kludge's look: magenta accent, yellow warnings, dark-gray chrome,
    /// popups on `#141620`.
    fn default() -> Self {
        Self {
            accent: Color::LightMagenta,
            muted: Color::DarkGray,
            ok: Color::LightGreen,
            warn: Color::LightYellow,
            error: Color::LightRed,
            fg: Color::Reset,
            bg: Color::Reset,
            overlay_bg: Some(Color::Rgb(0x14, 0x16, 0x20)),
            selection: Color::Rgb(0x3b, 0x4b, 0x78),
        }
    }
}

impl Theme {
    /// Parse `#rrggbb`, `rrggbb`, `#rgb` or `rgb` into an RGB colour.
    pub fn from_hex(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        if !h.is_ascii() {
            return None;
        }
        let nib = |i: usize| u8::from_str_radix(&h[i..=i], 16).ok();
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        match h.len() {
            6 => Some(Color::Rgb(byte(0)?, byte(2)?, byte(4)?)),
            3 => Some(Color::Rgb(nib(0)? * 17, nib(1)? * 17, nib(2)? * 17)),
            _ => None,
        }
    }

    /// Set the overlay background from a hex string; an unparsable
    /// string (or `""`) means "no fill", i.e. the terminal default.
    pub fn with_overlay_hex(mut self, s: &str) -> Self {
        self.overlay_bg = Self::from_hex(s);
        self
    }

    /// Set the accent from a hex string, keeping the current one when it
    /// does not parse.
    pub fn with_accent_hex(mut self, s: &str) -> Self {
        if let Some(c) = Self::from_hex(s) {
            self.accent = c;
        }
        self
    }

    /// The colour a log level is shown in.
    pub fn level(&self, level: tracing::Level) -> Color {
        match level {
            tracing::Level::ERROR => self.error,
            tracing::Level::WARN => self.warn,
            tracing::Level::INFO => self.ok,
            _ => self.muted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parses_long_and_short_forms() {
        assert_eq!(
            Theme::from_hex("#141620"),
            Some(Color::Rgb(0x14, 0x16, 0x20))
        );
        assert_eq!(Theme::from_hex("ff8000"), Some(Color::Rgb(255, 128, 0)));
        assert_eq!(Theme::from_hex("#fa0"), Some(Color::Rgb(255, 170, 0)));
        assert_eq!(Theme::from_hex("#12345"), None);
        assert_eq!(Theme::from_hex("zzzzzz"), None);
        assert_eq!(Theme::from_hex("ééé"), None);
        assert_eq!(Theme::default().with_overlay_hex("").overlay_bg, None);
        assert_eq!(
            Theme::default().with_accent_hex("nope").accent,
            Color::LightMagenta
        );
    }
}
