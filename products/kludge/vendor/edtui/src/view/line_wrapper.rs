use crate::helper::{char_width, span_width, split_str_at};
use ratatui_core::text::Span;
use std::borrow::Cow;

#[derive(Default)]
pub(crate) struct LineWrapper;

// KLUDGE-PATCH: breakindent — the narrowest a continuation row may get;
// a deeper indent wraps without one (vim's `breakindentopt=min:20`).
pub const BREAK_INDENT_MIN_WIDTH: usize = 20;

// KLUDGE-PATCH: breakindent — the cells a wrapped row's continuation rows
// are shifted by: the line's leading whitespace, or 0 when that would
// leave less than `BREAK_INDENT_MIN_WIDTH` cells.
pub fn break_indent_width(line: &[char], max_width: usize, tab_width: usize) -> usize {
    let w: usize = line
        .iter()
        .take_while(|c| **c == ' ' || **c == '\t')
        .map(|c| char_width(*c, tab_width))
        .sum();
    if w == 0 || w + BREAK_INDENT_MIN_WIDTH > max_width {
        0
    } else {
        w
    }
}

impl LineWrapper {
    // KLUDGE-PATCH: breakindent — visual rows a line takes when wrapped.
    pub(crate) fn row_count(
        line: &[char],
        max_width: usize,
        tab_width: usize,
        break_indent: bool,
    ) -> usize {
        if !break_indent {
            let width = crate::helper::chars_width(line, tab_width);
            return Self::determine_split(width, max_width).len();
        }
        let indent = break_indent_width(line, max_width, tab_width);
        Self::wrap_line_indent(line, max_width, tab_width, indent)
            .len()
            .max(1)
    }

    /// Splits a given line width into multiple smaller widths, ensuring each width
    /// is no larger than the specified maximum width.
    pub(crate) fn determine_split(line_width: usize, max_width: usize) -> Vec<usize> {
        if line_width == 0 {
            return vec![0];
        }

        let mut remaining_width = line_width;
        let mut split_widths = Vec::new();

        while remaining_width > 0 {
            let current_chunk = std::cmp::min(remaining_width, max_width);
            split_widths.push(current_chunk);
            remaining_width = remaining_width.saturating_sub(max_width);
        }

        split_widths
    }

    pub(crate) fn wrap_line(line: &[char], max_width: usize, tab_width: usize) -> Vec<Vec<char>> {
        // KLUDGE-PATCH: breakindent — the indent-aware version with none.
        Self::wrap_line_indent(line, max_width, tab_width, 0)
    }

    // KLUDGE-PATCH: breakindent — rows after the first are `indent` narrower.
    pub(crate) fn wrap_line_indent(
        line: &[char],
        max_width: usize,
        tab_width: usize,
        indent: usize,
    ) -> Vec<Vec<char>> {
        let mut lines = Vec::new();
        let mut line_width = 0;
        let mut current_line = Vec::new();
        let mut limit = max_width;

        for &ch in line {
            let char_width = char_width(ch, tab_width);

            if line_width + char_width > limit {
                lines.push(current_line.clone());
                current_line.clear();
                line_width = 0;
                limit = max_width.saturating_sub(indent).max(1);
            }

            current_line.push(ch);
            line_width += char_width;
        }

        if !current_line.is_empty() {
            lines.push(current_line);
        }

        lines
    }

    pub(crate) fn wrap_spans(
        spans: Vec<Span<'_>>,
        max_width: usize,
        tab_width: usize,
    ) -> Vec<Vec<Span<'_>>> {
        // KLUDGE-PATCH: breakindent — the indent-aware version with none.
        Self::wrap_spans_indent(spans, max_width, tab_width, 0)
    }

    // KLUDGE-PATCH: breakindent — `wrap_spans` where every row after the
    // first is `indent` cells narrower (it is drawn shifted right by that).
    pub(crate) fn wrap_spans_indent(
        spans: Vec<Span<'_>>,
        max_width: usize,
        tab_width: usize,
        indent: usize,
    ) -> Vec<Vec<Span<'_>>> {
        let mut wrapped_lines = Vec::new();
        let mut current_line = Vec::new();
        let mut current_line_width = 0;
        let mut limit = max_width;
        let rest_width = max_width.saturating_sub(indent).max(1);

        for span in spans {
            // If adding this span exceeds the max width, handle wrapping
            if current_line_width + span_width(&span, tab_width) > limit {
                let mut remaining_span = span.clone();
                let mut split_at = limit - current_line_width;

                while span_width(&remaining_span, tab_width) > split_at {
                    let (fitting_part, rest) =
                        Self::split_span_at(remaining_span, split_at, tab_width);
                    current_line.push(fitting_part.clone());
                    wrapped_lines.push(current_line.clone());

                    // Prepare for the next line
                    current_line.clear();
                    remaining_span = rest;
                    limit = rest_width; // KLUDGE-PATCH: breakindent
                    split_at = limit;
                }

                // Add remaining part to the current line
                current_line_width = span_width(&remaining_span, tab_width);
                current_line.push(remaining_span);
            } else {
                // No wrapping needed, just add the span
                current_line_width += span_width(&span, tab_width);
                current_line.push(span);
            }
        }

        // Add any remaining content as the last line
        if !current_line.is_empty() {
            wrapped_lines.push(current_line);
        }

        wrapped_lines
    }

    fn split_str_at(s: Cow<'_, str>, split_at: usize, tab_width: usize) -> (String, String) {
        let mut current_width = 0;
        for (i, ch) in s.chars().enumerate() {
            current_width += char_width(ch, tab_width);
            if current_width > split_at {
                let (a, b) = split_str_at(s, i);
                return (a.to_string(), b.to_string());
            }
        }

        (s.to_string(), String::new())
    }

    fn split_span_at(span: Span, split_at: usize, tab_width: usize) -> (Span, Span) {
        let (a, b) = Self::split_str_at(span.content, split_at, tab_width);
        (Span::styled(a, span.style), Span::styled(b, span.style))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrap_spans() {
        let spans = vec![Span::raw("Hello"), Span::raw("World")];
        let wrapped_spans = LineWrapper::wrap_spans(spans, 3, 0);

        assert_eq!(wrapped_spans[0], vec![Span::raw("Hel")]);
        assert_eq!(wrapped_spans[1], vec![Span::raw("lo"), Span::raw("W")]);
        assert_eq!(wrapped_spans[2], vec![Span::raw("orl")]);
        assert_eq!(wrapped_spans[3], vec![Span::raw("d")]);
    }

    #[test]
    fn test_wrap_spans_with_emoji() {
        let spans = vec![Span::raw("Hell🙂!")];
        let wrapped_spans = LineWrapper::wrap_spans(spans, 4, 0);

        assert_eq!(wrapped_spans[0], vec![Span::raw("Hell")]);
        assert_eq!(wrapped_spans[1], vec![Span::raw("🙂!")]);
    }

    #[test]
    fn test_split_span_at_with_emoji() {
        let span = Span::raw("🙂!");
        let (left, right) = LineWrapper::split_span_at(span, 2, 0);

        assert_eq!(left, Span::raw("🙂"));
        assert_eq!(right, Span::raw("!"));
    }

    fn test_line_wrapper_determine_split() {
        let line_widths = LineWrapper::determine_split(5, 3);

        assert_eq!(line_widths[0], 3);
        assert_eq!(line_widths[1], 2);

        let line_widths = LineWrapper::determine_split(6, 3);

        assert_eq!(line_widths[0], 3);
        assert_eq!(line_widths[1], 3);
    }
}
