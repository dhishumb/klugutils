//! Auto-pairs for insert mode: the decision only, as pure functions.
//!
//! Typing an opener inserts its closer when the next character is
//! whitespace, a closer or the end of the line; typing a closer over the
//! twin auto-pairs just inserted steps over it; `Backspace` between an
//! empty pair removes both. `'` is not paired after a word character
//! (apostrophes) nor in Rust (lifetimes); Markdown pairs backticks only.

/// The closer `open` pairs with, for the characters auto-pairs handles.
#[must_use]
pub fn pair_for(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What typing one character does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairAction {
    /// Insert `open` and `close`, cursor between them.
    Pair(char, char),
    /// Move over the closer already under the cursor.
    StepOver,
    /// Nothing special: insert the character.
    Plain,
}

/// Whether `ext` is Markdown prose.
fn markdown(ext: Option<&str>) -> bool {
    matches!(ext, Some("md" | "markdown" | "mdx"))
}

/// Decide what typing `c` does between `prev` and `next` (the
/// characters before and under the cursor; `None` at line edges).
/// `next_is_auto` says the character under the cursor is a closer
/// auto-pairs inserted.
#[must_use]
pub fn on_char(
    c: char,
    prev: Option<char>,
    next: Option<char>,
    ext: Option<&str>,
    next_is_auto: bool,
) -> PairAction {
    if next_is_auto && next == Some(c) && (is_closer(c) || is_quote(c)) {
        return PairAction::StepOver;
    }
    let Some(close) = pair_for(c) else {
        return PairAction::Plain;
    };
    if markdown(ext) && c != '`' {
        return PairAction::Plain;
    }
    if c == '\'' && (matches!(ext, Some("rs")) || prev.is_some_and(is_word)) {
        return PairAction::Plain;
    }
    let free = next.is_none_or(|n| n.is_whitespace() || is_closer(n));
    if !free {
        return PairAction::Plain;
    }
    // A quote right after a word char (`r"`, `f"` are fine; `it's` isn't
    // handled here) still pairs; only `'` is special-cased above.
    PairAction::Pair(c, close)
}

/// Whether `Backspace` between `prev` and `next` removes both (an empty
/// pair).
#[must_use]
pub fn on_backspace(prev: Option<char>, next: Option<char>) -> bool {
    matches!((prev, next), (Some(p), Some(n)) if pair_for(p) == Some(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openers_pair_before_space_closer_or_eol() {
        for (o, c) in [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('`', '`')] {
            assert_eq!(on_char(o, None, None, None, false), PairAction::Pair(o, c));
            assert_eq!(
                on_char(o, Some('x'), Some(' '), None, false),
                PairAction::Pair(o, c)
            );
            assert_eq!(
                on_char(o, None, Some(')'), None, false),
                PairAction::Pair(o, c)
            );
            assert_eq!(
                on_char(o, None, Some('x'), None, false),
                PairAction::Plain,
                "{o} before a word"
            );
        }
    }

    #[test]
    fn closers_step_over_only_their_auto_twin() {
        assert_eq!(
            on_char(')', Some('('), Some(')'), None, true),
            PairAction::StepOver
        );
        assert_eq!(
            on_char(')', Some('('), Some(')'), None, false),
            PairAction::Plain
        );
        assert_eq!(
            on_char('"', Some('a'), Some('"'), None, true),
            PairAction::StepOver
        );
    }

    #[test]
    fn apostrophes_lifetimes_and_markdown() {
        assert_eq!(
            on_char('\'', Some('t'), None, None, false),
            PairAction::Plain,
            "it's"
        );
        assert_eq!(
            on_char('\'', Some(' '), None, None, false),
            PairAction::Pair('\'', '\'')
        );
        assert_eq!(
            on_char('\'', Some('<'), None, Some("rs"), false),
            PairAction::Plain,
            "'a"
        );
        assert_eq!(
            on_char('(', None, None, Some("md"), false),
            PairAction::Plain
        );
        assert_eq!(
            on_char('"', None, None, Some("md"), false),
            PairAction::Plain
        );
        assert_eq!(
            on_char('`', None, None, Some("md"), false),
            PairAction::Pair('`', '`')
        );
    }

    #[test]
    fn backspace_removes_an_empty_pair() {
        assert!(on_backspace(Some('('), Some(')')));
        assert!(on_backspace(Some('"'), Some('"')));
        assert!(!on_backspace(Some('('), Some('x')));
        assert!(!on_backspace(None, Some(')')));
    }
}
