//! Keys as a terminal sends them (xterm, normal cursor mode).

pub const ESC: &str = "\x1b";
pub const ENTER: &str = "\r";
pub const TAB: &str = "\t";
pub const BACKSPACE: &str = "\x7f";
pub const SPACE: &str = " ";
pub const UP: &str = "\x1b[A";
pub const DOWN: &str = "\x1b[B";
pub const RIGHT: &str = "\x1b[C";
pub const LEFT: &str = "\x1b[D";
pub const HOME: &str = "\x1b[H";
pub const END: &str = "\x1b[F";
pub const PGUP: &str = "\x1b[5~";
pub const PGDN: &str = "\x1b[6~";
pub const F1: &str = "\x1bOP";
pub const F2: &str = "\x1bOQ";
pub const F3: &str = "\x1bOR";
pub const F4: &str = "\x1bOS";
pub const F5: &str = "\x1b[15~";
pub const F9: &str = "\x1b[20~";

/// `Ctrl+<c>` for a letter.
pub fn ctrl(c: char) -> String {
    char::from((c.to_ascii_lowercase() as u8) & 0x1f).to_string()
}
