use bitflags::bitflags;

use crate::color::Color;

bitflags! {
    /// Per-cell style attributes.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Flags: u16 {
        const BOLD = 1 << 0;
        const FAINT = 1 << 1;
        const ITALIC = 1 << 2;
        const UNDERLINE = 1 << 3;
        const INVERSE = 1 << 4;
        const STRIKETHROUGH = 1 << 5;
        const BLINK = 1 << 6;
        const HIDDEN = 1 << 7;
        /// First half of a wide character (CJK, some emoji).
        const WIDE = 1 << 8;
        /// Second cell occupied by a wide character; carries no glyph.
        const WIDE_CONTINUATION = 1 << 9;
    }
}

#[derive(Debug, Clone)]
pub struct Cell {
    /// Glyph for this cell. Empty for blank cells. Multi-char strings allow
    /// combining sequences (e.g. base + combining accent) to live in one cell.
    pub ch: String,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: String::new(),
            fg: Color::Default,
            bg: Color::Default,
            flags: Flags::empty(),
        }
    }
}

impl Cell {
    pub fn blank() -> Self {
        Self::default()
    }

    pub fn contents(&self) -> &str {
        &self.ch
    }

    pub fn fg(&self) -> Color {
        self.fg
    }

    pub fn bg(&self) -> Color {
        self.bg
    }

    pub fn bold(&self) -> bool {
        self.flags.contains(Flags::BOLD)
    }

    pub fn faint(&self) -> bool {
        self.flags.contains(Flags::FAINT)
    }

    pub fn italic(&self) -> bool {
        self.flags.contains(Flags::ITALIC)
    }

    pub fn underline(&self) -> bool {
        self.flags.contains(Flags::UNDERLINE)
    }

    pub fn inverse(&self) -> bool {
        self.flags.contains(Flags::INVERSE)
    }

    pub fn is_wide(&self) -> bool {
        self.flags.contains(Flags::WIDE)
    }

    pub fn is_wide_continuation(&self) -> bool {
        self.flags.contains(Flags::WIDE_CONTINUATION)
    }

    pub fn reset(&mut self) {
        self.ch.clear();
        self.fg = Color::Default;
        self.bg = Color::Default;
        self.flags = Flags::empty();
    }
}
