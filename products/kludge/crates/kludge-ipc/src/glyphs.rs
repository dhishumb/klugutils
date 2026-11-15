//! Measured glyph widths, and the backend that acts on them.
//!
//! Some terminals advance the cursor two cells for characters ratatui
//! budgets one for (East-Asian *ambiguous* width: ellipsis, em dash,
//! arrows, geometric shapes, accented Latin-1 letters ...). kludge's own
//! chrome is ASCII, but a user's file, a diff or an HTTP body can hold
//! them, and every such row shifts and breaks the pane border.
//!
//! The client measures its terminal once at attach: it prints one or
//! two representatives of each [`PROBE_GROUPS`] entry, each followed by
//! a cursor-position request, and [`classify`]s the replies into a
//! [`GlyphWidths`]. That rides up in `TermCaps`; the session wraps its
//! backend in a [`NormalizingBackend`], which swaps any cell whose
//! symbol falls in a measured-wide range for a same-width ASCII
//! stand-in. A terminal that draws everything narrow gets an empty set
//! and untouched frames.
//!
//! Tables here are written as code points, not char literals: the
//! source-scan glyph guard (`kludge-core/src/glyph_scan.rs`) rejects
//! non-ASCII literals, and none of these are ever drawn.

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use serde::{Deserialize, Serialize};

/// Which code-point ranges this terminal draws wider than one cell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlyphWidths {
    /// Inclusive `(first, last)` code-point ranges to substitute.
    /// Empty means nothing to do.
    pub wide_ranges: Vec<(u32, u32)>,
    /// Box-drawing / block elements measured wide. Informational only
    /// (logged): borders are never substituted.
    pub borders_wide: bool,
}

impl GlyphWidths {
    /// True when no range needs substituting.
    pub fn is_empty(&self) -> bool {
        self.wide_ranges.is_empty()
    }

    /// True when `c` falls in a measured-wide range.
    pub fn is_wide(&self, c: char) -> bool {
        let c = c as u32;
        self.wide_ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi)
    }

    /// One-line summary for the server log:
    /// `2 wide groups: punctuation, arrows` or `none`.
    pub fn describe(&self) -> String {
        let names: Vec<&str> = PROBE_GROUPS
            .iter()
            .filter(|g| g.substitute && g.ranges.iter().any(|r| self.wide_ranges.contains(r)))
            .map(|g| g.name)
            .collect();
        let mut out = if names.is_empty() {
            "none".to_string()
        } else {
            format!("{} wide groups: {}", names.len(), names.join(", "))
        };
        if self.borders_wide {
            out.push_str(" (box-drawing / block measured wide; left alone)");
        }
        out
    }
}

/// One measured class of characters: probe `reps`, and if any of them
/// advances other than one cell, every code point in `ranges` is wide.
#[derive(Debug)]
pub struct ProbeGroup {
    pub name: &'static str,
    pub reps: &'static [u32],
    pub ranges: &'static [(u32, u32)],
    /// False for borders: measured and logged, never substituted.
    pub substitute: bool,
}

/// The control probe (`a`). It must advance exactly one cell, or the
/// whole measurement is untrusted.
pub const CONTROL: u32 = 0x61;

/// Every group the probe measures, in probe order (after [`CONTROL`]).
pub const PROBE_GROUPS: &[ProbeGroup] = &[
    ProbeGroup {
        name: "latin-1 letters",
        reps: &[0xE9], // e acute
        ranges: &[(0xC0, 0xFF)],
        substitute: true,
    },
    ProbeGroup {
        name: "latin-1 symbols",
        reps: &[0xB7, 0xA7], // middle dot, section sign
        ranges: &[(0xA1, 0xBF)],
        substitute: true,
    },
    ProbeGroup {
        name: "punctuation",
        reps: &[0x2026, 0x2014], // ellipsis, em dash
        ranges: &[(0x2010, 0x2027), (0x2030, 0x205E)],
        substitute: true,
    },
    ProbeGroup {
        name: "letterlike",
        reps: &[0x2122, 0x2126], // trade mark, ohm
        ranges: &[(0x2100, 0x214F)],
        substitute: true,
    },
    ProbeGroup {
        name: "arrows",
        reps: &[0x2192, 0x2194], // right arrow, left-right arrow
        ranges: &[(0x2190, 0x21FF)],
        substitute: true,
    },
    ProbeGroup {
        name: "math",
        reps: &[0x2211, 0x2260], // n-ary sum, not equal
        ranges: &[(0x2200, 0x22FF)],
        substitute: true,
    },
    ProbeGroup {
        name: "technical",
        reps: &[0x2387, 0x2318], // alternative key, place of interest
        ranges: &[(0x2300, 0x23FF)],
        substitute: true,
    },
    ProbeGroup {
        name: "geometric",
        reps: &[0x25BE, 0x25CF], // small down triangle, black circle
        ranges: &[(0x25A0, 0x25FF)],
        substitute: true,
    },
    ProbeGroup {
        name: "misc symbols",
        reps: &[0x2602, 0x2605], // umbrella, black star
        ranges: &[(0x2600, 0x26FF)],
        substitute: true,
    },
    ProbeGroup {
        name: "dingbats",
        reps: &[0x2713, 0x2717], // check mark, ballot x
        ranges: &[(0x2700, 0x27BF)],
        substitute: true,
    },
    ProbeGroup {
        name: "box drawing",
        reps: &[0x2502], // light vertical
        ranges: &[(0x2500, 0x257F)],
        substitute: false,
    },
    ProbeGroup {
        name: "block elements",
        reps: &[0x258C], // left half block
        ranges: &[(0x2580, 0x259F)],
        substitute: false,
    },
];

/// Every probed code point, in the order the probe prints them:
/// [`CONTROL`] first, then each group's representatives.
pub fn probe_chars() -> Vec<u32> {
    std::iter::once(CONTROL)
        .chain(PROBE_GROUPS.iter().flat_map(|g| g.reps.iter().copied()))
        .collect()
}

/// The probe, as one write: home the cursor, then for each probed char
/// `CR <char> ESC[6n` (so each measurement starts from column 1), then
/// `CR ESC[2K` to wipe the line again.
pub fn build_probe_bytes() -> Vec<u8> {
    let mut out = b"\x1b[H".to_vec();
    let mut tmp = [0u8; 4];
    for cp in probe_chars() {
        let c = char::from_u32(cp).unwrap_or('?');
        out.push(b'\r');
        out.extend_from_slice(c.encode_utf8(&mut tmp).as_bytes());
        out.extend_from_slice(b"\x1b[6n");
    }
    out.extend_from_slice(b"\r\x1b[2K");
    out
}

/// Pull every cursor-position report (`ESC [ row ; col R`) out of
/// `bytes` and return each one's advance from column 1 (`col - 1`).
/// Anything else in the stream is ignored.
pub fn parse_cpr_replies(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != 0x1b || bytes[i + 1] != b'[' {
            i += 1;
            continue;
        }
        let mut j = i + 2;
        let row_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == row_start || j >= bytes.len() || bytes[j] != b';' {
            i += 1;
            continue;
        }
        j += 1;
        let col_start = j;
        let mut col: u32 = 0;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            col = col
                .saturating_mul(10)
                .saturating_add(u32::from(bytes[j] - b'0'));
            j += 1;
        }
        if j == col_start || j >= bytes.len() || bytes[j] != b'R' {
            i += 1;
            continue;
        }
        out.push(col.saturating_sub(1).min(u32::from(u16::MAX)) as u16);
        i = j + 1;
    }
    out
}

/// Turn the probe's advances (one per [`probe_chars`] entry, in order)
/// into a [`GlyphWidths`]. A short or long reply list, or a control
/// that didn't advance exactly one cell, is untrusted: empty result.
pub fn classify(advances: &[u16]) -> GlyphWidths {
    let expected = 1 + PROBE_GROUPS.iter().map(|g| g.reps.len()).sum::<usize>();
    if advances.len() != expected || advances[0] != 1 {
        return GlyphWidths::default();
    }
    let mut out = GlyphWidths::default();
    let mut rest = &advances[1..];
    for g in PROBE_GROUPS {
        let (mine, tail) = rest.split_at(g.reps.len());
        rest = tail;
        if mine.iter().all(|&a| a == 1) {
            continue;
        }
        if g.substitute {
            out.wide_ranges.extend_from_slice(g.ranges);
        } else {
            out.borders_wide = true;
        }
    }
    out
}

/// Accent-stripped ASCII for U+00C0..=U+00FF, one byte per code point.
const LATIN1_LETTERS: &[u8; 64] =
    b"AAAAAAACEEEEIIIIDNOOOOOxOUUUUY?saaaaaaaceeeeiiiidnooooo/ouuuuy?y";

/// Named stand-ins; anything else in a wide range becomes `?`.
const STAND_INS: &[(u32, u8)] = &[
    (0x00AB, b'<'), // left guillemet
    (0x00B0, b'o'), // degree
    (0x00B7, b'.'), // middle dot
    (0x00BB, b'>'), // right guillemet
    (0x2010, b'-'),
    (0x2011, b'-'),
    (0x2012, b'-'),
    (0x2013, b'-'), // en dash
    (0x2014, b'-'), // em dash
    (0x2015, b'-'),
    (0x2018, b'\''),
    (0x2019, b'\''),
    (0x201C, b'"'),
    (0x201D, b'"'),
    (0x2022, b'.'), // bullet
    (0x2023, b'>'), // triangular bullet
    (0x2026, b'.'), // ellipsis
    (0x2032, b'\''),
    (0x2039, b'<'),
    (0x203A, b'>'), // single right angle quote
    (0x2190, b'<'),
    (0x2191, b'^'),
    (0x2192, b'>'),
    (0x2193, b'v'),
    (0x2194, b'-'),
    (0x21D0, b'<'),
    (0x21D2, b'>'),
    (0x2212, b'-'), // minus sign
    (0x2217, b'*'),
    (0x2248, b'~'),
    (0x2260, b'!'), // not equal
    (0x2264, b'<'),
    (0x2265, b'>'),
    (0x2387, b'Y'), // alternative key (branch glyph)
    (0x25A0, b'#'),
    (0x25A1, b'#'),
    (0x25B2, b'^'),
    (0x25B4, b'^'),
    (0x25B6, b'>'),
    (0x25B8, b'>'),
    (0x25BC, b'v'),
    (0x25BE, b'v'),
    (0x25C0, b'<'),
    (0x25C2, b'<'),
    (0x25CB, b'o'),
    (0x25CF, b'o'),
    (0x2605, b'*'),
    (0x2606, b'*'),
    (0x2713, b'+'), // check mark
    (0x2714, b'+'),
    (0x2715, b'x'),
    (0x2716, b'x'),
    (0x2717, b'x'), // ballot x
    (0x2718, b'x'),
    (0x276E, b'<'),
    (0x276F, b'>'),
];

/// The ASCII stand-in for `c` (no range check).
pub fn stand_in(c: char) -> u8 {
    let cp = c as u32;
    if (0xC0..=0xFF).contains(&cp) {
        return LATIN1_LETTERS[(cp - 0xC0) as usize];
    }
    STAND_INS
        .iter()
        .find(|&&(k, _)| k == cp)
        .map_or(b'?', |&(_, v)| v)
}

/// `symbol` rewritten for `widths`, or `None` to draw it as-is.
///
/// Only a one-cell symbol whose first char is in a wide range is
/// touched — a genuinely two-cell symbol (CJK, emoji) already has its
/// neighbour budgeted, and swapping it for one ASCII byte would leave
/// that neighbour unpainted. ASCII and box-drawing / block elements
/// are never touched.
pub fn normalize_symbol(symbol: &str, widths: &GlyphWidths) -> Option<char> {
    let first = symbol.chars().next()?;
    if first.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&first) || !widths.is_wide(first) {
        return None;
    }
    if ratatui::text::Span::raw(symbol).width() != 1 {
        return None;
    }
    Some(stand_in(first) as char)
}

/// A backend wrapper that substitutes measured-wide glyphs on the way
/// out. With an empty [`GlyphWidths`] it forwards untouched.
///
/// It sees only ratatui's diff (the changed cells), so the cost is one
/// pass over what changed, not the whole buffer.
pub struct NormalizingBackend<B> {
    inner: B,
    widths: GlyphWidths,
}

impl<B> NormalizingBackend<B> {
    /// Wrap `inner`, substituting glyphs in `widths`' ranges.
    pub fn new(inner: B, widths: GlyphWidths) -> Self {
        Self { inner, widths }
    }

    /// Replace the measurement (a re-attach from another terminal).
    pub fn set_widths(&mut self, widths: GlyphWidths) {
        self.widths = widths;
    }

    /// The current measurement.
    pub fn widths(&self) -> &GlyphWidths {
        &self.widths
    }

    /// The wrapped backend.
    pub fn inner(&self) -> &B {
        &self.inner
    }

    /// The wrapped backend, mutably.
    pub fn inner_mut(&mut self) -> &mut B {
        &mut self.inner
    }
}

impl<B: Backend> Backend for NormalizingBackend<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        if self.widths.is_empty() {
            return self.inner.draw(content);
        }
        let cells: Vec<(u16, u16, &Cell)> = content.collect();
        let mapped: Vec<Option<Cell>> = cells
            .iter()
            .map(|(_, _, cell)| {
                if cell.skip {
                    return None;
                }
                let c = normalize_symbol(cell.symbol(), &self.widths)?;
                let mut out = (*cell).clone();
                out.set_char(c);
                Some(out)
            })
            .collect();
        self.inner.draw(
            cells
                .iter()
                .zip(&mapped)
                .map(|(&(x, y, cell), m)| (x, y, m.as_ref().unwrap_or(cell))),
        )
    }

    fn append_lines(&mut self, n: u16) -> Result<(), Self::Error> {
        self.inner.append_lines(n)
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> Result<Size, Self::Error> {
        self.inner.size()
    }

    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier, Style};

    use super::*;

    fn punct() -> GlyphWidths {
        GlyphWidths {
            wide_ranges: vec![(0x2010, 0x2027), (0x2030, 0x205E)],
            borders_wide: false,
        }
    }

    fn all_wide() -> GlyphWidths {
        let n = probe_chars().len();
        let mut adv = vec![2u16; n];
        adv[0] = 1;
        classify(&adv)
    }

    #[test]
    fn probe_bytes_have_one_cpr_request_per_probe_char() {
        let bytes = build_probe_bytes();
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.starts_with("\x1b[H\ra\x1b[6n\r\u{e9}\x1b[6n"));
        assert_eq!(s.matches("\x1b[6n").count(), probe_chars().len());
        assert!(s.ends_with("\r\x1b[2K"));
    }

    /// Every representative is one cell to ratatui; otherwise a correct
    /// "2" reading would mark its group wide for the wrong reason.
    #[test]
    fn every_representative_is_one_cell_to_ratatui() {
        for cp in probe_chars() {
            let s = char::from_u32(cp).unwrap().to_string();
            assert_eq!(ratatui::text::Span::raw(&s).width(), 1, "U+{cp:04X}");
        }
    }

    #[test]
    fn parse_reads_advances_and_skips_noise() {
        let bytes = b"\x1b[1;2Rjunk\x1b[12;3R\x1b[5n\x1b[1;R\x1b[;2R\x1b[40;1R\x1b[2";
        assert_eq!(parse_cpr_replies(bytes), vec![1, 2, 0]);
        assert!(parse_cpr_replies(b"").is_empty());
    }

    #[test]
    fn classify_all_narrow_is_empty() {
        let n = probe_chars().len();
        assert_eq!(classify(&vec![1; n]), GlyphWidths::default());
        assert_eq!(classify(&vec![1; n]).describe(), "none");
    }

    #[test]
    fn classify_marks_a_group_wide_on_any_representative() {
        let n = probe_chars().len();
        let mut adv = vec![1u16; n];
        // Index: control, latin-1 letters (1), latin-1 symbols (2), then
        // punctuation's first rep is index 4; arrows' second rep is 9.
        adv[4] = 2;
        adv[9] = 2;
        let g = classify(&adv);
        assert_eq!(
            g.wide_ranges,
            vec![(0x2010, 0x2027), (0x2030, 0x205E), (0x2190, 0x21FF)]
        );
        assert!(!g.borders_wide);
        assert_eq!(g.describe(), "2 wide groups: punctuation, arrows");
    }

    #[test]
    fn classify_never_substitutes_borders() {
        let n = probe_chars().len();
        let mut adv = vec![1u16; n];
        adv[n - 2] = 2; // box drawing
        adv[n - 1] = 2; // block
        let g = classify(&adv);
        assert!(g.wide_ranges.is_empty());
        assert!(g.borders_wide);
        assert!(g.describe().starts_with("none"));
    }

    #[test]
    fn classify_distrusts_bad_control_or_short_replies() {
        let n = probe_chars().len();
        let mut adv = vec![2u16; n];
        adv[0] = 2;
        assert!(classify(&adv).is_empty(), "control wide");
        assert!(classify(&vec![2; n - 1]).is_empty(), "short");
        assert!(classify(&[]).is_empty(), "no responder");
    }

    #[test]
    fn normalize_maps_the_named_stand_ins() {
        let w = all_wide();
        let cases = [
            ("\u{2026}", '.'),
            ("\u{2014}", '-'),
            ("\u{2013}", '-'),
            ("\u{b7}", '.'),
            ("\u{2022}", '.'),
            ("\u{2192}", '>'),
            ("\u{2190}", '<'),
            ("\u{2191}", '^'),
            ("\u{2193}", 'v'),
            ("\u{25b8}", '>'),
            ("\u{25b6}", '>'),
            ("\u{203a}", '>'),
            ("\u{25be}", 'v'),
            ("\u{25bc}", 'v'),
            ("\u{25cf}", 'o'),
            ("\u{25cb}", 'o'),
            ("\u{2713}", '+'),
            ("\u{2717}", 'x'),
            ("\u{2387}", 'Y'),
            ("\u{2260}", '!'),
            ("\u{e9}", 'e'),
            ("\u{e0}", 'a'),
            ("\u{f1}", 'n'),
            ("\u{fc}", 'u'),
            ("\u{c9}", 'E'),
            ("\u{2211}", '?'),
            // A grapheme cluster: judged by its first char.
            ("\u{2026}\u{301}", '.'),
        ];
        for (sym, want) in cases {
            assert_eq!(normalize_symbol(sym, &w), Some(want), "{sym:?}");
        }
    }

    #[test]
    fn normalize_leaves_ascii_borders_and_wide_cjk_alone() {
        let w = all_wide();
        for sym in [
            "a", " ", "\u{2502}", "\u{2500}", "\u{258c}", "\u{4e2d}", "\u{231a}", "",
        ] {
            assert_eq!(normalize_symbol(sym, &w), None, "{sym:?}");
        }
        // Outside the marked ranges.
        assert_eq!(normalize_symbol("\u{2192}", &punct()), None);
        assert_eq!(normalize_symbol("\u{2026}", &GlyphWidths::default()), None);
    }

    fn row(term: &Terminal<NormalizingBackend<TestBackend>>, y: u16) -> String {
        let buf = term.backend().inner().buffer();
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn backend_substitutes_and_keeps_style() {
        let mut term =
            Terminal::new(NormalizingBackend::new(TestBackend::new(8, 1), punct())).unwrap();
        let style = Style::default().fg(Color::Red).add_modifier(Modifier::BOLD);
        term.draw(|f| {
            let buf = f.buffer_mut();
            buf.set_string(0, 0, "a\u{2026}b\u{2502}\u{e9}", style);
        })
        .unwrap();
        assert_eq!(row(&term, 0), "a.b\u{2502}\u{e9}   ");
        let cell = &term.backend().inner().buffer()[(1, 0)];
        assert_eq!(cell.fg, Color::Red);
        assert!(cell.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn backend_with_empty_ranges_passes_through() {
        let mut term = Terminal::new(NormalizingBackend::new(
            TestBackend::new(6, 1),
            GlyphWidths::default(),
        ))
        .unwrap();
        term.draw(|f| {
            f.buffer_mut()
                .set_string(0, 0, "a\u{2026}b\u{e9}", Style::default());
        })
        .unwrap();
        assert_eq!(row(&term, 0), "a\u{2026}b\u{e9}  ");
    }

    #[test]
    fn backend_leaves_skip_cells_alone() {
        let mut backend = NormalizingBackend::new(TestBackend::new(3, 1), punct());
        let mut skip = Cell::new("\u{2026}");
        skip.set_skip(true);
        let plain = Cell::new("\u{2026}");
        backend
            .draw([(0u16, 0u16, &skip), (1, 0, &plain)].into_iter())
            .unwrap();
        let buf = backend.inner().buffer();
        assert_eq!(buf[(0, 0)].symbol(), "\u{2026}");
        assert_eq!(buf[(1, 0)].symbol(), ".");
    }
}
