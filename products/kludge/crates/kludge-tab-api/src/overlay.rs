//! Opaque overlay backgrounds.
//!
//! kludge paints no background of its own — tabs inherit the terminal
//! palette, and since 4.0.3 so do popups by default. Every popup /
//! overlay clears its area through [`clear`], which resets the cells
//! (`ratatui::widgets::Clear`) and then fills them with `[ui]
//! overlay_background` when one is set: in a transparent terminal the
//! default background is see-through, so a popup drawn over whatever
//! sits behind the window is hard to read, and a colour fixes that.
//! The default is `"none"`: no fill, the terminal's own background.
//!
//! The colour is process-wide (config is shared by every session), so a
//! global is the right home: [`set_background`] is called once at
//! startup and again on `!reload`.

use std::cell::Cell;
use std::sync::RwLock;

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Clear, Widget},
};

static BACKGROUND: RwLock<Option<Color>> = RwLock::new(None);

thread_local! {
    static THREAD_BACKGROUND: Cell<Option<Option<Color>>> = const { Cell::new(None) };
}

/// Set the background overlays are filled with; `None` keeps the
/// terminal's default (transparent) background.
pub fn set_background(c: Option<Color>) {
    *BACKGROUND.write().unwrap_or_else(|e| e.into_inner()) = c;
}

/// Override the overlay background for renders on **this thread**
/// only: `Some(bg)` wins over the process-wide colour, `None` lifts
/// the override. For tests that render many screens on one thread
/// while other threads build their own `Services` (each of which sets
/// the shared colour); production code never calls it.
pub fn set_thread_background(bg: Option<Option<Color>>) {
    THREAD_BACKGROUND.with(|c| c.set(bg));
}

/// The background overlays are currently filled with.
pub fn background() -> Option<Color> {
    if let Some(bg) = THREAD_BACKGROUND.with(|c| c.get()) {
        return bg;
    }
    *BACKGROUND.read().unwrap_or_else(|e| e.into_inner())
}

/// Convert an `(r, g, b)` triple (e.g. `UiConfig::overlay_rgb`) to a
/// ratatui colour.
pub fn rgb(c: Option<(u8, u8, u8)>) -> Option<Color> {
    c.map(|(r, g, b)| Color::Rgb(r, g, b))
}

/// Clear `area` for an overlay: reset its cells, then fill them with
/// the configured overlay background (if any).
pub fn clear(frame: &mut Frame, area: Rect) {
    clear_buf(frame.buffer_mut(), area, background());
}

/// Clear `area` for a popup that hosts a full editor: reset its cells
/// and fill nothing, so the editor inherits the terminal palette like
/// the Editor tab (the Notes editor, the Git commit / PR body).
pub fn clear_plain(frame: &mut Frame, area: Rect) {
    clear_buf(frame.buffer_mut(), area, None);
}

/// [`clear`] against a raw buffer with an explicit colour.
pub fn clear_buf(buf: &mut Buffer, area: Rect, bg: Option<Color>) {
    let area = area.intersection(buf.area);
    Clear.render(area, buf);
    if let Some(c) = bg {
        buf.set_style(area, Style::default().bg(c));
    }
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
    fn clear_plain_resets_even_when_a_background_is_set() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut term = Terminal::new(TestBackend::new(10, 4)).unwrap();
        let bg = Color::Rgb(0x14, 0x16, 0x20);
        let area = Rect::new(2, 1, 5, 2);
        term.draw(|f| {
            let full = f.area();
            // What an overlay fill left behind.
            clear_buf(f.buffer_mut(), full, Some(bg));
            f.buffer_mut()
                .set_string(2, 1, "xxxxx", Style::default().bg(bg));
            clear_plain(f, area);
        })
        .unwrap();
        let buf = term.backend().buffer();
        for y in 1..3 {
            for x in 2..7 {
                assert_eq!(buf[(x, y)].bg, Color::Reset, "({x}, {y})");
                assert_eq!(buf[(x, y)].symbol(), " ");
            }
        }
        // Outside the area keeps its fill.
        assert_eq!(buf[(0, 0)].bg, bg);
    }

    #[test]
    fn a_thread_override_wins_on_its_thread_only() {
        let bg = Color::Rgb(9, 9, 9);
        set_thread_background(Some(Some(bg)));
        assert_eq!(background(), Some(bg));
        // Another thread reads the process-wide colour, untouched.
        let other = std::thread::spawn(background).join().unwrap();
        assert_ne!(other, Some(bg));
        set_thread_background(None);
        assert_eq!(background(), other);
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
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for c in std::fs::read_dir(&crates).unwrap().flatten() {
            rs_files(&c.path().join("src"), &mut files);
        }
        assert!(
            files.len() > 20,
            "scan found too few files: {}",
            files.len()
        );
        let mut bad = Vec::new();
        for f in &files {
            if f.ends_with("kludge-tab-api/src/overlay.rs") {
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
            "use kludge_tab_api::overlay::clear instead of a bare Clear:\n{}",
            bad.join("\n")
        );
    }
}
