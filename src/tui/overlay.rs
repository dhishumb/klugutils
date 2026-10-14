//! Opaque overlay backgrounds.
//!
//! The shell paints no background of its own — views inherit the
//! terminal palette. `ratatui::widgets::Clear` resets cells to the
//! terminal's *default* background, which in a transparent terminal is
//! see-through, so a popup drawn over a busy view (or over whatever sits
//! behind the window) is hard to read. Every popup / overlay clears its
//! area through [`clear`] instead, which fills it with the theme's
//! `overlay_bg` after the reset.
//!
//! Lifted from kludge's `overlay.rs`; the colour comes from the
//! [`Theme`] every `render` already receives instead of a process-wide
//! global.

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Clear, Widget},
};

use crate::tui::theme::Theme;

/// Convert an `(r, g, b)` triple (e.g. from config) to a ratatui colour.
pub fn rgb(c: Option<(u8, u8, u8)>) -> Option<Color> {
    c.map(|(r, g, b)| Color::Rgb(r, g, b))
}

/// Clear `area` for an overlay: reset its cells, then fill them with
/// the theme's overlay background (if any).
pub fn clear(frame: &mut Frame, area: Rect, theme: &Theme) {
    clear_buf(frame.buffer_mut(), area, theme.overlay_bg);
}

/// [`clear`] against a raw buffer with an explicit colour.
pub fn clear_buf(buf: &mut Buffer, area: Rect, bg: Option<Color>) {
    let area = area.intersection(buf.area);
    Clear.render(area, buf);
    if let Some(c) = bg {
        buf.set_style(area, Style::default().bg(c));
    }
}

/// A `width` x `height` rect centred in `area` (clamped to it).
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn clear_fills_bg_when_set_and_resets_when_none() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        buf.set_string(0, 0, "xxxxxxxxxx", Style::default().bg(Color::Red));
        let area = Rect::new(2, 0, 4, 2);
        clear_buf(&mut buf, area, Some(Color::Rgb(0x14, 0x16, 0x20)));
        for y in 0..2 {
            for x in 2..6 {
                let c = &buf[(x, y)];
                assert_eq!(c.bg, Color::Rgb(0x14, 0x16, 0x20));
                assert_eq!(c.symbol(), " ");
            }
        }
        // Outside the area is untouched.
        assert_eq!(buf[(0, 0)].bg, Color::Red);
        assert_eq!(buf[(0, 0)].symbol(), "x");

        clear_buf(&mut buf, area, None);
        for x in 2..6 {
            assert_eq!(buf[(x, 0)].bg, Color::Reset);
            assert_eq!(buf[(x, 0)].symbol(), " ");
        }
    }

    #[test]
    fn clear_clips_to_the_buffer() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        clear_buf(&mut buf, Rect::new(2, 1, 10, 10), Some(Color::Blue));
        assert_eq!(buf[(3, 1)].bg, Color::Blue);
        assert_eq!(buf[(1, 1)].bg, Color::Reset);
    }

    #[test]
    fn rgb_maps_config_triples() {
        assert_eq!(rgb(Some((1, 2, 3))), Some(Color::Rgb(1, 2, 3)));
        assert_eq!(rgb(None), None);
    }

    #[test]
    fn centered_clamps_and_centres() {
        let a = Rect::new(0, 1, 80, 22);
        assert_eq!(centered(a, 40, 6), Rect::new(20, 9, 40, 6));
        assert_eq!(centered(a, 200, 50), a);
    }

    fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                rs_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Every overlay clears through [`clear`]; a bare `Clear` render
    /// would reset to the transparent default background again.
    #[test]
    fn no_bare_clear_renders_outside_overlay_rs() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rs_files(&src_dir, &mut files);
        assert!(
            files.len() >= 14,
            "scan found too few files: {}",
            files.len()
        );
        let mut bad = Vec::new();
        for f in &files {
            if f.ends_with("src/tui/overlay.rs") {
                continue;
            }
            let src = std::fs::read_to_string(f).unwrap();
            for (i, line) in src.lines().enumerate() {
                let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                if compact.contains("render_widget(Clear")
                    || compact.contains("render_widget(ratatui::widgets::Clear")
                    || compact.contains("render_widget(widgets::Clear")
                    || compact.contains("Clear.render(")
                {
                    bad.push(format!("{}:{}: {}", f.display(), i + 1, line.trim()));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "use crate::tui::overlay::clear instead of a bare Clear:\n{}",
            bad.join("\n")
        );
    }
}
