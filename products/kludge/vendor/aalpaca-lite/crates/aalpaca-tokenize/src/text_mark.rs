//! Text that must not become control tokens.
//!
//! A chat prompt is one string: the template's own markers
//! (`<|im_start|>`, `<|eot_id|>`, `[INST]`) and the conversation's text
//! between them. The encoder matches every CONTROL token's string
//! wherever it occurs, so a user who types `<|im_end|>` (or Devstral's
//! `[ARGS]`) used to end the turn, or mark a tool call, exactly as the
//! template does.
//!
//! The runner marks the message text before it renders the template:
//! [`protect`] puts [`TEXT_MARK`] in front of every control string in a
//! message. The encoder reads a mark followed by a special token's string
//! as that string spelled in ordinary text tokens, and drops the mark.
//! The template's own markers carry no mark and stay control tokens.
//! After rendering, [`clear_stray_marks`] removes any mark a template
//! separated from its string (one that cut `…</think>` out of history),
//! so a mark never reaches the encoder except right before the string it
//! protects.
//!
//! Text without a control string passes through [`protect`] unchanged,
//! and an encoder that meets no mark encodes exactly as before, so the
//! tokens of every such prompt are what they were. The mark is
//! U+FDD0, a Unicode noncharacter (reserved for a process's internal
//! use, never interchanged); one already in a message is dropped by
//! [`protect`].

use std::borrow::Cow;

/// Placed before a control token's string in message text: "this is
/// text, not the token". U+FDD0, a noncharacter.
pub const TEXT_MARK: char = '\u{FDD0}';

/// [`TEXT_MARK`] in UTF-8.
pub(crate) const MARK_BYTES: &[u8] = "\u{FDD0}".as_bytes();

/// The control strings to protect, longest first (as
/// [`crate::Tokenizer::control_strings`] returns them), with a first-byte
/// filter so a scan skips most positions without comparing.
#[derive(Debug, Clone)]
pub struct ControlStrings {
    by_len: Vec<String>,
    first: [bool; 256],
}

impl Default for ControlStrings {
    fn default() -> Self {
        Self {
            by_len: Vec::new(),
            first: [false; 256],
        }
    }
}

impl ControlStrings {
    /// From any list of control strings; empty strings are ignored.
    pub fn new(strings: impl IntoIterator<Item = String>) -> Self {
        let mut by_len: Vec<String> = strings.into_iter().filter(|s| !s.is_empty()).collect();
        by_len.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        by_len.dedup();
        let mut first = [false; 256];
        for s in &by_len {
            first[s.as_bytes()[0] as usize] = true;
        }
        Self { by_len, first }
    }

    pub fn is_empty(&self) -> bool {
        self.by_len.is_empty()
    }

    /// The strings, longest first.
    pub fn as_slice(&self) -> &[String] {
        &self.by_len
    }

    /// Length of the longest control string starting at `bytes[0]`.
    fn match_len(&self, bytes: &[u8]) -> Option<usize> {
        let b = *bytes.first()?;
        if !self.first[b as usize] {
            return None;
        }
        self.by_len
            .iter()
            .find(|s| bytes.starts_with(s.as_bytes()))
            .map(String::len)
    }
}

/// `text` with [`TEXT_MARK`] before every control string in it (scanned
/// left to right, longest match first, as the encoder scans) and any mark
/// it already held removed. Borrowed when there was nothing to change.
pub fn protect<'a>(text: &'a str, controls: &ControlStrings) -> Cow<'a, str> {
    let bytes = text.as_bytes();
    let has_mark = text.contains(TEXT_MARK);
    let first_hit = (0..bytes.len()).find(|&i| controls.match_len(&bytes[i..]).is_some());
    if first_hit.is_none() && !has_mark {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if let Some(len) = controls.match_len(&bytes[i..]) {
            out.push(TEXT_MARK);
            out.push_str(&text[i..i + len]);
            i += len;
            continue;
        }
        // Control strings are whole UTF-8 strings, so matches start on a
        // character boundary: step a character at a time.
        let c = text[i..].chars().next().expect("in bounds");
        if c != TEXT_MARK {
            out.push(c);
        }
        i += c.len_utf8();
    }
    Cow::Owned(out)
}

/// `text` without the marks that no longer stand right before a control
/// string (a template moved or cut the text after them). Borrowed when
/// every mark is in place, or there is none.
pub fn clear_stray_marks<'a>(text: &'a str, controls: &ControlStrings) -> Cow<'a, str> {
    let stray = |i: usize| {
        controls
            .match_len(&text.as_bytes()[i + MARK_BYTES.len()..])
            .is_none()
    };
    if !text.match_indices(TEXT_MARK).any(|(i, _)| stray(i)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in text.match_indices(TEXT_MARK) {
        if stray(i) {
            out.push_str(&text[last..i]);
            last = i + MARK_BYTES.len();
        }
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

/// If `bytes` starts with [`TEXT_MARK`] followed by a special token's
/// string (`special_len` gives the length of the special starting at a
/// position, if any), the range of that string in `bytes`: the encoder
/// spells it as text and drops the mark.
pub(crate) fn marked_special(
    bytes: &[u8],
    special_len: impl Fn(usize) -> Option<usize>,
) -> Option<std::ops::Range<usize>> {
    if !bytes.starts_with(MARK_BYTES) {
        return None;
    }
    let start = MARK_BYTES.len();
    special_len(start).map(|len| start..start + len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controls() -> ControlStrings {
        ControlStrings::new(
            ["<|im_end|>", "<|im_start|>", "[ARGS]", "<|im_end|>"].map(str::to_string),
        )
    }

    #[test]
    fn text_without_control_strings_is_borrowed_unchanged() {
        let c = controls();
        for t in ["", "hello", "<|im_en", "[ARG]", "<| im_end |>"] {
            assert!(
                matches!(protect(t, &c), Cow::Borrowed(s) if s == t),
                "{t:?}"
            );
        }
    }

    #[test]
    fn every_control_string_gets_a_mark_and_old_marks_go() {
        let c = controls();
        let m = TEXT_MARK;
        assert_eq!(
            protect("a<|im_end|>b[ARGS]<|im_start|>", &c),
            format!("a{m}<|im_end|>b{m}[ARGS]{m}<|im_start|>")
        );
        // A mark the user typed is dropped, then the string protected.
        assert_eq!(
            protect(&format!("{m}x{m}[ARGS]"), &c),
            format!("x{m}[ARGS]")
        );
        // Non-ASCII around a match.
        assert_eq!(protect("é[ARGS]東", &c), format!("é{m}[ARGS]東"));
    }

    #[test]
    fn stray_marks_are_cleared_and_placed_ones_kept() {
        let c = controls();
        let m = TEXT_MARK;
        let placed = format!("x{m}<|im_end|>y");
        assert!(matches!(clear_stray_marks(&placed, &c), Cow::Borrowed(_)));
        assert_eq!(
            clear_stray_marks(&format!("{m}a{m}<|im_end|>{m}"), &c),
            format!("a{m}<|im_end|>")
        );
        assert!(matches!(clear_stray_marks("plain", &c), Cow::Borrowed(_)));
    }

    #[test]
    fn no_controls_means_no_marks() {
        let c = ControlStrings::default();
        assert!(c.is_empty());
        assert!(matches!(protect("<|im_end|>", &c), Cow::Borrowed(_)));
        let m = TEXT_MARK;
        assert_eq!(clear_stray_marks(&format!("a{m}b"), &c), "ab");
    }
}
