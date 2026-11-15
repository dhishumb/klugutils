use ratatui_core::{
    buffer::Buffer,
    layout::{Position, Rect},
    text::{Line, Span},
    widgets::Widget,
};

use crate::helper::{rect_indent_y, replace_tabs_in_span};

// KLUDGE-PATCH: breakindent — the wrapped lookup is called by path below.
use super::internal::find_position_in_spans;

/// An internal data type that represents a line for rendering.
/// A vector of spans represents a line. Wrapped lines consist
/// of an array of lines.
pub(super) enum RenderLine<'a> {
    // KLUDGE-PATCH: breakindent — the continuation rows' indent rides along.
    Wrapped(Vec<Vec<Span<'a>>>, usize),
    Single(Vec<Span<'a>>),
}

impl RenderLine<'_> {
    pub(super) fn num_lines(&self) -> usize {
        match self {
            RenderLine::Wrapped(lines, _) => lines.len().max(1),
            RenderLine::Single(_) => 1,
        }
    }

    /// Transforms from data coordinate to screen coordinate.
    pub(super) fn data_coordinate_to_screen_coordinate(
        &self,
        data_col: usize,
        area: Rect,
        tab_width: usize,
    ) -> Position {
        let index2 = match self {
            // KLUDGE-PATCH: breakindent — continuation rows start at `indent`.
            RenderLine::Wrapped(lines, indent) => super::internal::find_position_in_wrapped_spans_indent(
                lines,
                data_col,
                area.width as usize,
                tab_width,
                *indent,
            ),

            RenderLine::Single(line) => find_position_in_spans(line, data_col, tab_width),
        };

        Position::new(
            area.left() + (index2.col as u16).min(area.width),
            area.top() + index2.row as u16,
        )
    }

    pub(super) fn render(self, mut area: Rect, buf: &mut Buffer, tab_width: usize) {
        match self {
            RenderLine::Wrapped(lines, indent) => {
                for (i, line) in lines.into_iter().enumerate() {
                    if area.height == 0 {
                        break;
                    }

                    // KLUDGE-PATCH: breakindent — continuation rows shift right.
                    let row_area = if i > 0 && indent > 0 {
                        let dx = (indent as u16).min(area.width);
                        Rect {
                            x: area.x + dx,
                            width: area.width - dx,
                            ..area
                        }
                    } else {
                        area
                    };
                    render_line(row_area, buf, line, tab_width);
                    area = rect_indent_y(area, 1);
                }
            }
            RenderLine::Single(line) => render_line(area, buf, line, tab_width),
        }
    }
}

fn render_line(area: Rect, buf: &mut Buffer, mut line: Vec<Span>, tab_width: usize) {
    for span in &mut line {
        replace_tabs_in_span(span, tab_width);
    }

    Line::from(line).render(area, buf);
}
