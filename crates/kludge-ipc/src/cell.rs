//! Wire representation of a ratatui [`Cell`].
//!
//! Why mirror instead of serializing ratatui's types directly: ratatui
//! *does* derive serde for `Cell` behind its `serde` feature, but
//! `Color`'s `Deserialize` impl is built on `#[serde(untagged)]` (it
//! accepts both `"#FF00FF"` and the pre-0.26 `{"Rgb": [...]}` shape).
//! Untagged enums need a self-describing format; bincode is not one, so
//! decoding would fail at runtime. `Modifier` has the same hazard — it
//! is a bitflags type whose serde shape depends on `is_human_readable`.
//!
//! Mirroring also happens to be much denser, which matters when this is
//! the per-cell payload of every frame: a colour costs 1–4 bytes here
//! versus a 7-byte `"#FF00FF"` string, and modifiers cost 2 bytes.
//!
//! The mirror types are owned by kludge, so the protocol stays stable
//! across ratatui upgrades instead of silently changing shape.

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};
use serde::{Deserialize, Serialize};

/// Compact wire form of [`ratatui::style::Color`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireColor {
    Reset,
    /// One of the 16 ANSI colours, in ratatui's discriminant order.
    Named(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl From<Color> for WireColor {
    fn from(c: Color) -> Self {
        match c {
            Color::Reset => Self::Reset,
            Color::Black => Self::Named(0),
            Color::Red => Self::Named(1),
            Color::Green => Self::Named(2),
            Color::Yellow => Self::Named(3),
            Color::Blue => Self::Named(4),
            Color::Magenta => Self::Named(5),
            Color::Cyan => Self::Named(6),
            Color::Gray => Self::Named(7),
            Color::DarkGray => Self::Named(8),
            Color::LightRed => Self::Named(9),
            Color::LightGreen => Self::Named(10),
            Color::LightYellow => Self::Named(11),
            Color::LightBlue => Self::Named(12),
            Color::LightMagenta => Self::Named(13),
            Color::LightCyan => Self::Named(14),
            Color::White => Self::Named(15),
            Color::Rgb(r, g, b) => Self::Rgb(r, g, b),
            Color::Indexed(i) => Self::Indexed(i),
        }
    }
}

impl From<WireColor> for Color {
    fn from(c: WireColor) -> Self {
        match c {
            WireColor::Reset => Self::Reset,
            WireColor::Named(0) => Self::Black,
            WireColor::Named(1) => Self::Red,
            WireColor::Named(2) => Self::Green,
            WireColor::Named(3) => Self::Yellow,
            WireColor::Named(4) => Self::Blue,
            WireColor::Named(5) => Self::Magenta,
            WireColor::Named(6) => Self::Cyan,
            WireColor::Named(7) => Self::Gray,
            WireColor::Named(8) => Self::DarkGray,
            WireColor::Named(9) => Self::LightRed,
            WireColor::Named(10) => Self::LightGreen,
            WireColor::Named(11) => Self::LightYellow,
            WireColor::Named(12) => Self::LightBlue,
            WireColor::Named(13) => Self::LightMagenta,
            WireColor::Named(14) => Self::LightCyan,
            WireColor::Named(15) => Self::White,
            // Shouldn't happen from our own encoder, but an indexed
            // colour is a closer answer than a panic.
            WireColor::Named(other) => Self::Indexed(other),
            WireColor::Indexed(i) => Self::Indexed(i),
            WireColor::Rgb(r, g, b) => Self::Rgb(r, g, b),
        }
    }
}

/// Wire form of one terminal cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireCell {
    /// The grapheme cluster to draw — or, for image protocols, a whole
    /// escape sequence.
    pub symbol: String,
    pub fg: WireColor,
    pub bg: WireColor,
    pub underline_color: WireColor,
    /// `Modifier` bits. Sent as raw bits rather than via the bitflags
    /// serde impl, whose shape varies with `is_human_readable`.
    pub modifier: u16,
    /// ratatui's per-cell "don't paint me" flag.
    ///
    /// This one carries real weight: `ratatui-image` writes a whole
    /// image escape sequence into a single cell's symbol and marks the
    /// cells it visually covers as skipped. Inline images only survive
    /// the trip if this rides along with them.
    pub skip: bool,
}

impl From<&Cell> for WireCell {
    fn from(c: &Cell) -> Self {
        Self {
            symbol: c.symbol().to_string(),
            fg: c.fg.into(),
            bg: c.bg.into(),
            underline_color: c.underline_color.into(),
            modifier: c.modifier.bits(),
            skip: c.skip,
        }
    }
}

impl WireCell {
    /// Rebuild a ratatui [`Cell`] on the client side.
    pub fn to_cell(&self) -> Cell {
        let mut cell = Cell::default();
        cell.set_symbol(&self.symbol);
        cell.fg = self.fg.into();
        cell.bg = self.bg.into();
        cell.underline_color = self.underline_color.into();
        cell.modifier = Modifier::from_bits_truncate(self.modifier);
        cell.skip = self.skip;
        cell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_roundtrips_through_wire_form() {
        let cases = [
            Color::Reset,
            Color::Black,
            Color::White,
            Color::LightMagenta,
            Color::Indexed(200),
            Color::Rgb(1, 2, 3),
        ];
        for c in cases {
            let back: Color = WireColor::from(c).into();
            assert_eq!(back, c, "colour {c:?} did not round-trip");
        }
    }

    #[test]
    fn cell_roundtrips_including_style_and_skip() {
        let mut cell = Cell::default();
        cell.set_symbol("字");
        cell.fg = Color::Rgb(10, 20, 30);
        cell.bg = Color::Indexed(7);
        cell.underline_color = Color::LightRed;
        cell.modifier = Modifier::BOLD | Modifier::ITALIC;
        cell.skip = true;

        let back = WireCell::from(&cell).to_cell();
        assert_eq!(back.symbol(), "字");
        assert_eq!(back.fg, Color::Rgb(10, 20, 30));
        assert_eq!(back.bg, Color::Indexed(7));
        assert_eq!(back.underline_color, Color::LightRed);
        assert_eq!(back.modifier, Modifier::BOLD | Modifier::ITALIC);
        assert!(back.skip);
    }

    /// The image-protocol path: a whole escape sequence packed into one
    /// cell's symbol must survive bincode intact.
    #[test]
    fn escape_sequence_symbol_survives_encoding() {
        let mut cell = Cell::default();
        cell.set_symbol("\x1b_Gf=100,a=T,m=1;AAAA\x1b\\");
        let wire = WireCell::from(&cell);
        let bytes = bincode::serialize(&wire).expect("serialize");
        let decoded: WireCell = bincode::deserialize(&bytes).expect("deserialize");
        assert_eq!(decoded, wire);
        assert_eq!(decoded.to_cell().symbol(), "\x1b_Gf=100,a=T,m=1;AAAA\x1b\\");
    }
}
