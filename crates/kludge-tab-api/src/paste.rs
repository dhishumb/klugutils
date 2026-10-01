//! A terminal paste (`Event::Paste`) normalised for the input it lands in.
//!
//! The client enables bracketed paste, so a paste arrives as one string
//! rather than a keystroke burst. Single-line inputs take its first line;
//! multi-line inputs take it all with line endings folded to `\n`.

/// The first line of a paste, ready for a single-line field: a tab
/// becomes a space and other control characters are dropped.
pub fn paste_line(text: &str) -> String {
    let text = text.trim_start_matches(['\r', '\n']);
    text.lines()
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

/// A paste for a multi-line input: `\r\n` and lone `\r` become `\n`.
pub fn paste_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_line_input_keeps_only_the_first_line() {
        assert_eq!(paste_line("abc\ndef"), "abc");
        assert_eq!(paste_line("abc\r\ndef"), "abc");
        assert_eq!(paste_line("a\tb\u{7}c"), "a bc");
        // A paste that starts with a newline still yields its text.
        assert_eq!(paste_line("\nsecret\n"), "secret");
        assert_eq!(paste_line(""), "");
    }

    #[test]
    fn a_multi_line_input_keeps_every_line() {
        assert_eq!(paste_text("a\r\nb\rc\nd"), "a\nb\nc\nd");
    }
}
