//! Cursor shape + blink state, controlled via DECSCUSR (`CSI Ps SP q`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Bar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blink: bool,
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            blink: true,
        }
    }
}

impl CursorStyle {
    /// Decode a DECSCUSR parameter (`0`/`1` blink block, `2` steady block,
    /// `3` blink underline, `4` steady underline, `5` blink bar, `6` steady bar).
    pub fn from_decscusr(p: u16) -> Self {
        match p {
            0 | 1 => Self {
                shape: CursorShape::Block,
                blink: true,
            },
            2 => Self {
                shape: CursorShape::Block,
                blink: false,
            },
            3 => Self {
                shape: CursorShape::Underline,
                blink: true,
            },
            4 => Self {
                shape: CursorShape::Underline,
                blink: false,
            },
            5 => Self {
                shape: CursorShape::Bar,
                blink: true,
            },
            6 => Self {
                shape: CursorShape::Bar,
                blink: false,
            },
            _ => Self::default(),
        }
    }
}
