//! Find in page: the rules qutebrowser applies around `:search`, kept apart from the engine.
//!
//! - A command line starting with `/` or `?` is a search (qutebrowser's `command-accept`
//!   prefixes: `/` is `search -- TEXT`, `?` is `search -r -- TEXT`).
//! - `search.ignore_case`: `smart` searches case-sensitively only when the text has an
//!   uppercase letter.
//! - The engine reports the active match by ordinal; a step that lands before (forward) or
//!   after (backward) the previous match wrapped around the page.

use std::borrow::Cow;

/// The command a command line runs: `/TEXT` -> `search -- TEXT`, `?TEXT` ->
/// `search -r -- TEXT`, anything else unchanged.
pub fn command_line(text: &str) -> Cow<'_, str> {
    if let Some(rest) = text.strip_prefix('/') {
        Cow::Owned(format!("search -- {rest}"))
    } else if let Some(rest) = text.strip_prefix('?') {
        Cow::Owned(format!("search -r -- {rest}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The search typed after `/` or `?` on a command line: `(text, reverse)`.
pub fn typed(cmdline: &str) -> Option<(&str, bool)> {
    if let Some(rest) = cmdline.strip_prefix('/') {
        Some((rest, false))
    } else {
        cmdline.strip_prefix('?').map(|rest| (rest, true))
    }
}

/// Whether to match case for `text` under `search.ignore_case`.
pub fn match_case(ignore_case: &str, text: &str) -> bool {
    match ignore_case {
        "true" => false,
        "false" => true,
        _ => text.chars().any(char::is_uppercase),
    }
}

/// qutebrowser's message when a step wrapped around the page, if it did: `forward` is the
/// step's direction, `prev` and `now` the active match ordinals (1-based) before and after.
pub fn wrap_message(forward: bool, prev: i32, now: i32) -> Option<&'static str> {
    if prev <= 0 || now <= 0 {
        return None;
    }
    if forward && now < prev {
        Some("Search hit BOTTOM, continuing at TOP")
    } else if !forward && now > prev {
        Some("Search hit TOP, continuing at BOTTOM")
    } else {
        None
    }
}

/// qutebrowser's warning for a search without matches.
pub fn not_found(text: &str) -> String {
    format!("Text '{text}' not found on page!")
}

/// The statusbar line for a search result: `match N of M`.
pub fn match_message(ordinal: i32, count: i32) -> String {
    format!("match {ordinal} of {count}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_become_search() {
        assert_eq!(command_line("/foo"), "search -- foo");
        assert_eq!(command_line("?foo"), "search -r -- foo");
        // The text after the prefix is kept as typed: spaces, dashes, a leading `-`.
        assert_eq!(command_line("/two words "), "search -- two words ");
        assert_eq!(command_line("/-r"), "search -- -r");
        assert_eq!(command_line("?--"), "search -r -- --");
        // A bare prefix clears the search, as `:search` without text does.
        assert_eq!(command_line("/"), "search -- ");
        // Everything else is a command.
        assert_eq!(command_line(":open x"), ":open x");
        assert_eq!(command_line("open /x"), "open /x");
        assert_eq!(command_line(" /x"), " /x");
    }

    #[test]
    fn prefixed_lines_parse_as_search() {
        use crate::command::{CommandParser, ParserConfig};
        use crate::commands::builtin_commands;
        let reg = builtin_commands();
        let parser = CommandParser::new(false, true);
        for (line, text, reverse) in [
            ("/needle", "needle", false),
            ("?needle", "needle", true),
            ("/two words", "two words", false),
            ("/-r", "-r", false),
        ] {
            let cmd = command_line(line);
            let parsed = parser
                .parse_all(&cmd, &reg, &ParserConfig::default(), true, false)
                .unwrap();
            assert_eq!(parsed.len(), 1, "{line}");
            assert_eq!(parsed[0].name, "search");
            let args = reg
                .get("search")
                .unwrap()
                .parse_args(&parsed[0].args)
                .unwrap();
            assert_eq!(args.pos(0), Some(text), "{line}");
            assert_eq!(args.flag("reverse"), reverse, "{line}");
        }
    }

    #[test]
    fn typed_search() {
        assert_eq!(typed("/ne"), Some(("ne", false)));
        assert_eq!(typed("?ne"), Some(("ne", true)));
        assert_eq!(typed("/"), Some(("", false)));
        assert_eq!(typed(":open"), None);
        assert_eq!(typed(""), None);
    }

    #[test]
    fn smart_case() {
        assert!(!match_case("smart", "needle"));
        assert!(match_case("smart", "Needle"));
        assert!(!match_case("smart", "123 -"));
        assert!(match_case("smart", "straße Ä"));
        assert!(!match_case("true", "Needle"));
        assert!(match_case("false", "needle"));
    }

    #[test]
    fn wrap_messages() {
        assert_eq!(
            wrap_message(true, 3, 1),
            Some("Search hit BOTTOM, continuing at TOP")
        );
        assert_eq!(
            wrap_message(false, 1, 3),
            Some("Search hit TOP, continuing at BOTTOM")
        );
        assert_eq!(wrap_message(true, 1, 2), None);
        assert_eq!(wrap_message(false, 3, 2), None);
        // A single match stays where it is; unknown ordinals say nothing.
        assert_eq!(wrap_message(true, 1, 1), None);
        assert_eq!(wrap_message(true, 0, 1), None);
        assert_eq!(wrap_message(true, 2, 0), None);
    }

    #[test]
    fn messages() {
        assert_eq!(not_found("foo"), "Text 'foo' not found on page!");
        assert_eq!(match_message(2, 5), "match 2 of 5");
    }
}
