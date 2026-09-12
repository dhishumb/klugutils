// Minimal command palette for pyre.
//
// A single-line text buffer plus an ex-command parser. The GUI hosts the
// buffer in a bottom strip overlay. Vim-modal editing inside the palette is
// out of scope for v1; insert mode only.

use pyre_protocol::{FocusMove, SplitDir};

#[derive(Debug, Default, Clone)]
pub struct Palette {
    buffer: String,
    cursor: usize, // byte index
}

impl Palette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.buffer
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Number of chars before the cursor — useful for rendering.
    pub fn cursor_col(&self) -> usize {
        self.buffer[..self.cursor].chars().count()
    }

    pub fn insert_char(&mut self, c: char) {
        if c == '\n' || c == '\r' {
            return;
        }
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        self.buffer.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let prev = self.buffer[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.buffer.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        true
    }

    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = self.buffer[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
    }

    pub fn move_right(&mut self) {
        if self.cursor >= self.buffer.len() {
            return;
        }
        let rest = &self.buffer[self.cursor..];
        let step = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
        self.cursor = (self.cursor + step).min(self.buffer.len());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.buffer.len();
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
    }

    pub fn submit(&self) -> Result<Command, ParseError> {
        parse(self.buffer.trim())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl From<Direction> for FocusMove {
    fn from(d: Direction) -> Self {
        match d {
            Direction::Left => FocusMove::Left,
            Direction::Right => FocusMove::Right,
            Direction::Up => FocusMove::Up,
            Direction::Down => FocusMove::Down,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Split(SplitDir),
    Close,
    Focus(Direction),
    /// `:rename <name>` — rename the currently-attached session.
    RenameSession(String),
    /// `:new <name>` — open / attach to a session by that name.
    NewSession(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("empty input")]
    Empty,
    #[error("unknown command: {0}")]
    Unknown(String),
    #[error("usage: focus left|right|up|down (or h|j|k|l)")]
    BadFocus,
    #[error("usage: rename <new-name>")]
    BadRename,
    #[error("usage: new <session-name>")]
    BadNew,
}

pub fn parse(input: &str) -> Result<Command, ParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ParseError::Empty);
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    match parts.as_slice() {
        ["sp"] | ["split"] => Ok(Command::Split(SplitDir::Horizontal)),
        ["vsp"] | ["vsplit"] => Ok(Command::Split(SplitDir::Vertical)),
        ["close"] | ["q"] | ["quit"] | ["x"] => Ok(Command::Close),
        ["focus"] => Err(ParseError::BadFocus),
        ["focus", arg] => focus_arg(arg)
            .map(Command::Focus)
            .ok_or(ParseError::BadFocus),
        ["rename"] => Err(ParseError::BadRename),
        ["rename", name] => Ok(Command::RenameSession((*name).to_string())),
        ["new"] | ["session"] => Err(ParseError::BadNew),
        ["new", name] | ["session", name] => Ok(Command::NewSession((*name).to_string())),
        [name, ..] => Err(ParseError::Unknown((*name).to_string())),
        [] => Err(ParseError::Empty),
    }
}

fn focus_arg(s: &str) -> Option<Direction> {
    match s {
        "left" | "h" => Some(Direction::Left),
        "right" | "l" => Some(Direction::Right),
        "up" | "k" => Some(Direction::Up),
        "down" | "j" => Some(Direction::Down),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_backspace() {
        let mut p = Palette::new();
        for c in "split".chars() {
            p.insert_char(c);
        }
        assert_eq!(p.text(), "split");
        assert_eq!(p.cursor(), 5);
        p.backspace();
        assert_eq!(p.text(), "spli");
    }

    #[test]
    fn parses_short_aliases() {
        assert_eq!(parse("sp"), Ok(Command::Split(SplitDir::Horizontal)));
        assert_eq!(parse("vsp"), Ok(Command::Split(SplitDir::Vertical)));
        assert_eq!(parse("q"), Ok(Command::Close));
        assert_eq!(parse("close"), Ok(Command::Close));
    }

    #[test]
    fn parses_focus() {
        assert_eq!(parse("focus left"), Ok(Command::Focus(Direction::Left)));
        assert_eq!(parse("focus h"), Ok(Command::Focus(Direction::Left)));
        assert_eq!(parse("focus j"), Ok(Command::Focus(Direction::Down)));
    }

    #[test]
    fn rejects_unknown() {
        assert!(matches!(parse("nope"), Err(ParseError::Unknown(_))));
        assert_eq!(parse(""), Err(ParseError::Empty));
        assert_eq!(parse("focus sideways"), Err(ParseError::BadFocus));
    }

    #[test]
    fn parses_rename() {
        assert_eq!(
            parse("rename work"),
            Ok(Command::RenameSession("work".into()))
        );
        assert_eq!(parse("rename"), Err(ParseError::BadRename));
    }

    #[test]
    fn parses_new_session() {
        assert_eq!(parse("new home"), Ok(Command::NewSession("home".into())));
        assert_eq!(
            parse("session home"),
            Ok(Command::NewSession("home".into()))
        );
        assert_eq!(parse("new"), Err(ParseError::BadNew));
    }

    #[test]
    fn cursor_navigation() {
        let mut p = Palette::new();
        for c in "abc".chars() {
            p.insert_char(c);
        }
        p.move_left();
        assert_eq!(p.cursor(), 2);
        p.move_home();
        assert_eq!(p.cursor(), 0);
        p.move_end();
        assert_eq!(p.cursor(), 3);
    }
}
