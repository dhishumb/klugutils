use bitflags::bitflags;

bitflags! {
    /// Terminal-wide modes (DEC private + ANSI).
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct TermMode: u32 {
        const CURSOR_HIDDEN     = 1 << 0;
        const ALT_SCREEN        = 1 << 1;
        const BRACKETED_PASTE   = 1 << 2;
        const AUTOWRAP          = 1 << 3;
        const APPLICATION_CURSOR = 1 << 4;
        const APPLICATION_KEYPAD = 1 << 5;
        // Mouse reporting modes — at most one of these "level" bits should be set.
        const MOUSE_X10         = 1 << 8;   // DEC 9
        const MOUSE_CLICK       = 1 << 9;   // DEC 1000
        const MOUSE_BUTTON      = 1 << 10;  // DEC 1002
        const MOUSE_MOTION      = 1 << 11;  // DEC 1003
        const MOUSE_SGR         = 1 << 12;  // DEC 1006 (encoding flag, orthogonal)
        const FOCUS_REPORT      = 1 << 13;  // DEC 1004
        const ORIGIN            = 1 << 14;
    }
}

impl TermMode {
    pub fn defaults() -> Self {
        TermMode::AUTOWRAP
    }

    pub fn mouse_enabled(self) -> bool {
        self.intersects(
            TermMode::MOUSE_X10
                | TermMode::MOUSE_CLICK
                | TermMode::MOUSE_BUTTON
                | TermMode::MOUSE_MOTION,
        )
    }
}
