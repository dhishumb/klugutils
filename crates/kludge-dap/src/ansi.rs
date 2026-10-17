//! The program's output and its ANSI escapes (plan 5.0.2 A). A debuggee
//! prints colour (`ESC [ <params> m`, SGR) more often than not - a
//! banner, a log level - and VS Code's Debug Console shows it. kludge
//! keeps the SGR sequences in the trace and drops every other escape
//! ([`clean_output`]); the editor turns a line's SGR into styled ranges
//! of its plain text ([`sgr_segments`]), so no cell ever holds an escape
//! (a pane's cells go to every attached client as they are).
//!
//! No ratatui here: [`AnsiStyle`] is this crate's own, and the editor
//! maps it onto `ratatui::Style`.

use std::borrow::Cow;

const ESC: char = '\x1b';

/// A colour an SGR sequence names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnsiColor {
    /// The 16 named colours: 0..7 normal (`30-37`), 8..15 bright (`90-97`).
    Named(u8),
    /// The 256-colour palette (`38;5;n`).
    Index(u8),
    /// True colour (`38;2;r;g;b`).
    Rgb(u8, u8, u8),
}

/// The text attributes in force after a run of SGR sequences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AnsiStyle {
    pub fg: Option<AnsiColor>,
    pub bg: Option<AnsiColor>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
}

impl AnsiStyle {
    /// No attribute set: the terminal's default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Apply one SGR sequence's parameters: `0` resets, `1 2 3 4 7` set,
    /// `22 23 24 27` clear, `30-37` / `90-97` / `40-47` / `100-107` the
    /// named colours, `39` / `49` the default, `38;5;n` / `48;5;n` and
    /// `38;2;r;g;b` / `48;2;r;g;b` the extended ones. An empty list is
    /// `0`; unknown parameters are ignored.
    pub fn apply(&mut self, params: &[u16]) {
        if params.is_empty() {
            *self = Self::default();
            return;
        }
        let mut i = 0;
        while i < params.len() {
            match params[i] {
                0 => *self = Self::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                7 => self.reverse = true,
                22 => {
                    self.bold = false;
                    self.dim = false;
                }
                23 => self.italic = false,
                24 => self.underline = false,
                27 => self.reverse = false,
                p @ 30..=37 => self.fg = Some(AnsiColor::Named((p - 30) as u8)),
                p @ 90..=97 => self.fg = Some(AnsiColor::Named((p - 90 + 8) as u8)),
                p @ 40..=47 => self.bg = Some(AnsiColor::Named((p - 40) as u8)),
                p @ 100..=107 => self.bg = Some(AnsiColor::Named((p - 100 + 8) as u8)),
                39 => self.fg = None,
                49 => self.bg = None,
                p @ (38 | 48) => {
                    let byte = |k: usize| params.get(k).and_then(|&v| u8::try_from(v).ok());
                    let colour = match params.get(i + 1) {
                        Some(5) => {
                            let c = byte(i + 2).map(AnsiColor::Index);
                            i += 2;
                            c
                        }
                        Some(2) => {
                            let c = match (byte(i + 2), byte(i + 3), byte(i + 4)) {
                                (Some(r), Some(g), Some(b)) => Some(AnsiColor::Rgb(r, g, b)),
                                _ => None,
                            };
                            i += 4;
                            c
                        }
                        _ => None,
                    };
                    if let Some(c) = colour {
                        if p == 38 {
                            self.fg = Some(c);
                        } else {
                            self.bg = Some(c);
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// The compact SGR sequence that sets this style from the default;
    /// empty for the default.
    pub fn to_sgr(&self) -> String {
        if self.is_default() {
            return String::new();
        }
        let mut p: Vec<String> = Vec::new();
        for (on, code) in [
            (self.bold, "1"),
            (self.dim, "2"),
            (self.italic, "3"),
            (self.underline, "4"),
            (self.reverse, "7"),
        ] {
            if on {
                p.push(code.into());
            }
        }
        for (colour, base, bright, ext) in [(self.fg, 30, 90, 38), (self.bg, 40, 100, 48)] {
            match colour {
                Some(AnsiColor::Named(n)) if n < 8 => p.push((base + n as u16).to_string()),
                Some(AnsiColor::Named(n)) => p.push((bright + (n as u16 & 7)).to_string()),
                Some(AnsiColor::Index(n)) => p.push(format!("{ext};5;{n}")),
                Some(AnsiColor::Rgb(r, g, b)) => p.push(format!("{ext};2;{r};{g};{b}")),
                None => {}
            }
        }
        format!("\x1b[{}m", p.join(";"))
    }
}

/// An SGR sequence's parameter bytes (between `ESC [` and `m`) as
/// numbers, or `None` when they are not plain SGR parameters (a private
/// marker like `?`): digits, `;` and `:` (sub-parameters are read as
/// parameters); an empty field is `0`.
fn sgr_params(raw: &str) -> Option<Vec<u16>> {
    if !raw
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b';' || b == b':')
    {
        return None;
    }
    if raw.is_empty() {
        return Some(Vec::new());
    }
    Some(
        raw.split([';', ':'])
            .map(|f| {
                f.parse::<u16>()
                    .unwrap_or(if f.is_empty() { 0 } else { u16::MAX })
            })
            .collect(),
    )
}

/// One escape sequence read from the text after its `ESC`.
enum Escape<'a> {
    /// `ESC [ <params> m` with plain SGR parameters (the parameter text).
    Sgr(&'a str),
    /// Any other sequence, or one cut off by the end of the text: dropped.
    Other,
}

/// Read the escape sequence at the start of `rest` (the text after an
/// `ESC`): what it is and how many bytes of `rest` it takes.
fn read_escape(rest: &str) -> (Escape<'_>, usize) {
    let mut chars = rest.char_indices();
    match chars.next() {
        // CSI: parameters and intermediates, then one final byte.
        Some((_, '[')) => {
            for (i, n) in chars {
                if ('\x40'..='\x7e').contains(&n) {
                    let params = &rest[1..i];
                    if n == 'm' && sgr_params(params).is_some() {
                        return (Escape::Sgr(params), i + 1);
                    }
                    return (Escape::Other, i + 1);
                }
            }
            (Escape::Other, rest.len())
        }
        // OSC: up to BEL or ESC \.
        Some((_, ']')) => {
            let mut esc = false;
            for (i, n) in chars {
                if n == '\x07' || (esc && n == '\\') {
                    return (Escape::Other, i + n.len_utf8());
                }
                esc = n == ESC;
            }
            (Escape::Other, rest.len())
        }
        // A two-character sequence (`ESC (B`, `ESC =`): the charset ones
        // take one more.
        Some((_, c @ ('(' | ')' | '*' | '+'))) => {
            let len = c.len_utf8() + chars.next().map_or(0, |(_, n)| n.len_utf8());
            (Escape::Other, len)
        }
        Some((_, c)) => (Escape::Other, c.len_utf8()),
        None => (Escape::Other, 0),
    }
}

/// The program's output as the trace keeps it: SGR sequences (colours)
/// stay, every other escape (cursor moves, `OSC` titles, charsets) goes,
/// a carriage return not followed by a newline starts its line over (a
/// progress bar's last state is what stays; the colour in force there
/// is kept), and other control characters go; `\n` and `\t` stay. A
/// text with none of them is returned as it is.
pub fn clean_output(text: &str) -> Cow<'_, str> {
    clean_from(text, AnsiStyle::default())
}

/// [`clean_output`] for a text that starts under `style` (what the
/// category's last output left): a line started over by `\r` puts back
/// the style in force at that point.
pub(crate) fn clean_from(text: &str, style: AnsiStyle) -> Cow<'_, str> {
    if !text
        .bytes()
        .any(|b| b < 0x20 && b != b'\n' && b != b'\t' || b == 0x7f)
    {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    // The style at the start of the current line, and the one in force.
    let (mut line_style, mut cur) = (style, style);
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        i += c.len_utf8();
        match c {
            ESC => {
                let (esc, len) = read_escape(&text[i..]);
                if let Escape::Sgr(p) = esc {
                    out.push_str(&text[i - 1..i + len]);
                    if let Some(params) = sgr_params(p) {
                        cur.apply(&params);
                    }
                }
                i += len;
            }
            '\r' => {
                if !text[i..].starts_with('\n') {
                    let start = out.rfind('\n').map_or(0, |i| i + 1);
                    out.truncate(start);
                    // What the dropped text's SGR set still holds: from a
                    // reset, so whatever the line starts under is undone.
                    if cur != line_style {
                        out.push_str("\x1b[0m");
                        out.push_str(&cur.to_sgr());
                    }
                }
            }
            '\n' => {
                out.push(c);
                line_style = cur;
            }
            '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// A line's plain text (every escape sequence removed) and the byte
/// ranges of it each non-default SGR style covers, in order; adjacent
/// ranges of one style are merged. A line with no `ESC` is its own text
/// with no ranges.
pub fn sgr_segments(line: &str) -> (String, Vec<(usize, usize, AnsiStyle)>) {
    sgr_segments_from(line, AnsiStyle::default())
}

/// [`sgr_segments`] starting from `style` instead of the default.
fn sgr_segments_from(line: &str, mut style: AnsiStyle) -> (String, Vec<(usize, usize, AnsiStyle)>) {
    if !line.bytes().any(|b| b == 0x1b) {
        let segs = if style.is_default() || line.is_empty() {
            Vec::new()
        } else {
            vec![(0, line.len(), style)]
        };
        return (line.to_string(), segs);
    }
    let mut out = String::with_capacity(line.len());
    let mut segs: Vec<(usize, usize, AnsiStyle)> = Vec::new();
    let mut start = 0;
    let close = |segs: &mut Vec<(usize, usize, AnsiStyle)>, s: usize, e: usize, st: AnsiStyle| {
        if e <= s || st.is_default() {
            return;
        }
        if let Some(last) = segs.last_mut()
            && last.1 == s
            && last.2 == st
        {
            last.1 = e;
            return;
        }
        segs.push((s, e, st));
    };
    let mut rest = line;
    while let Some(at) = rest.find(ESC) {
        out.push_str(&rest[..at]);
        let (esc, len) = read_escape(&rest[at + 1..]);
        if let Escape::Sgr(p) = esc
            && let Some(params) = sgr_params(p)
        {
            let mut next = style;
            next.apply(&params);
            if next != style {
                close(&mut segs, start, out.len(), style);
                start = out.len();
                style = next;
            }
        }
        rest = &rest[at + 1 + len..];
    }
    out.push_str(rest);
    close(&mut segs, start, out.len(), style);
    (out, segs)
}

/// The text with every escape and control character the trace would not
/// keep gone and its colours removed too: what a one-line status shows.
pub fn plain_output(text: &str) -> Cow<'_, str> {
    match clean_output(text) {
        Cow::Borrowed(t) if !t.contains(ESC) => Cow::Borrowed(t),
        t => Cow::Owned(sgr_segments(&t).0),
    }
}

/// Make each line of `text` (already [`clean_output`]) stand alone: a
/// line that starts under a non-default style carried from the line
/// before (or from `state`, the style the last output of this category
/// left) gets that style's [`AnsiStyle::to_sgr`] in front. `state` ends
/// as the style in force after the text. Text with no `ESC` under the
/// default style is returned as it is.
pub(crate) fn carry_lines<'a>(text: &'a str, state: &mut AnsiStyle) -> Cow<'a, str> {
    if state.is_default() && !text.contains(ESC) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for (k, line) in text.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
        }
        if !line.is_empty() && !state.is_default() {
            out.push_str(&state.to_sgr());
        }
        out.push_str(line);
        let mut rest = line;
        while let Some(at) = rest.find(ESC) {
            let (esc, len) = read_escape(&rest[at + 1..]);
            if let Escape::Sgr(p) = esc
                && let Some(params) = sgr_params(p)
            {
                state.apply(&params);
            }
            rest = &rest[at + 1 + len..];
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(f: impl FnOnce(&mut AnsiStyle)) -> AnsiStyle {
        let mut s = AnsiStyle::default();
        f(&mut s);
        s
    }

    /// Each parameter, the extended colours, the clears and the resets.
    #[test]
    fn apply_reads_every_parameter() {
        let mut s = AnsiStyle::default();
        s.apply(&[1, 2, 3, 4, 7, 31, 42]);
        assert_eq!(
            s,
            AnsiStyle {
                fg: Some(AnsiColor::Named(1)),
                bg: Some(AnsiColor::Named(2)),
                bold: true,
                dim: true,
                italic: true,
                underline: true,
                reverse: true,
            }
        );
        s.apply(&[22, 23, 24, 27, 39, 49]);
        assert!(s.is_default(), "{s:?}");
        s.apply(&[97, 101]);
        assert_eq!(
            (s.fg, s.bg),
            (Some(AnsiColor::Named(15)), Some(AnsiColor::Named(9)))
        );
        s.apply(&[38, 5, 208, 48, 2, 1, 2, 3, 1]);
        assert_eq!(s.fg, Some(AnsiColor::Index(208)));
        assert_eq!(s.bg, Some(AnsiColor::Rgb(1, 2, 3)));
        assert!(
            s.bold,
            "the parameter after an extended colour still counts"
        );
        s.apply(&[0]);
        assert!(s.is_default());
        s.apply(&[32]);
        s.apply(&[]);
        assert!(s.is_default(), "an empty list is a reset");
        // Unknown parameters and a cut-off extended colour change nothing.
        s.apply(&[5, 53, 999, 38]);
        assert!(s.is_default(), "{s:?}");
        s.apply(&[38, 5, 300]);
        assert!(s.is_default(), "an index past 255 is no colour");
    }

    /// `to_sgr` reproduces the style from the default, compactly.
    #[test]
    fn to_sgr_round_trips() {
        assert_eq!(AnsiStyle::default().to_sgr(), "");
        let cases = [
            st(|s| s.fg = Some(AnsiColor::Named(2))),
            st(|s| {
                s.bold = true;
                s.fg = Some(AnsiColor::Named(10));
                s.bg = Some(AnsiColor::Named(4));
            }),
            st(|s| {
                s.underline = true;
                s.reverse = true;
                s.fg = Some(AnsiColor::Index(208));
                s.bg = Some(AnsiColor::Rgb(1, 2, 3));
            }),
            st(|s| {
                s.dim = true;
                s.italic = true;
                s.bg = Some(AnsiColor::Named(15));
            }),
        ];
        assert_eq!(cases[0].to_sgr(), "\x1b[32m");
        assert_eq!(cases[1].to_sgr(), "\x1b[1;92;44m");
        for want in cases {
            let sgr = want.to_sgr();
            let params = sgr_params(&sgr[2..sgr.len() - 1]).unwrap();
            let mut got = AnsiStyle::default();
            got.apply(&params);
            assert_eq!(got, want, "{sgr:?}");
        }
    }

    /// Plain text and the styled ranges: merged when adjacent and equal,
    /// a private `ESC[?m` dropped and ignored, `ESC[m` a reset, other
    /// escapes dropped, no ranges for a plain line.
    #[test]
    fn sgr_segments_splits_text_and_styles() {
        let green = st(|s| s.fg = Some(AnsiColor::Named(2)));
        let bold_green = st(|s| {
            s.bold = true;
            s.fg = Some(AnsiColor::Named(2));
        });
        assert_eq!(sgr_segments("plain"), ("plain".to_string(), vec![]));
        assert_eq!(sgr_segments(""), (String::new(), vec![]));
        assert_eq!(
            sgr_segments("\x1b[32mab\x1b[0m\x1b[32mcd\x1b[32mef\x1b[m gh"),
            ("abcdef gh".to_string(), vec![(0, 6, green)])
        );
        assert_eq!(
            sgr_segments("a\x1b[1;32mbc\x1b[?m\x1b[22md\x1b[0m"),
            ("abcd".to_string(), vec![(1, 3, bold_green), (3, 4, green)])
        );
        // Other escapes go; a sequence cut off by the line's end too.
        assert_eq!(
            sgr_segments("\x1b[2K\x1b]0;t\x07x\x1b(By\x1b[3"),
            ("xy".to_string(), vec![])
        );
        // Multi-byte text keeps byte ranges on char boundaries.
        let (text, segs) = sgr_segments("\u{2588}\x1b[31m\u{2588}\u{2588}\x1b[0m");
        assert_eq!(text, "\u{2588}\u{2588}\u{2588}");
        assert_eq!(segs.len(), 1);
        assert_eq!((segs[0].0, segs[0].1), (3, 9));
    }

    /// `clean_output` keeps SGR only, as whole sequences.
    #[test]
    fn clean_output_keeps_sgr_only() {
        assert!(matches!(clean_output("plain\tline\n"), Cow::Borrowed(_)));
        assert_eq!(
            clean_output(
                "\x1b[1;32m\u{2588} READY\x1b[0m\x1b]0;title\x07 \x1b(B\x1b[2K\x1b[?25l!\x1b[?m\n"
            ),
            "\x1b[1;32m\u{2588} READY\x1b[0m !\n"
        );
        assert_eq!(clean_output("a\r\nb\n"), "a\nb\n");
        assert_eq!(
            clean_output(" 10%\r 50%\r100%\ndone\x07\x08\n"),
            "100%\ndone\n"
        );
        // A line started over keeps the colour in force there, as a
        // reset and the style (so the line's carried start is undone).
        assert_eq!(
            clean_output("\x1b[32m 10%\r 50%\r100%\n"),
            "\x1b[0m\x1b[32m100%\n"
        );
        let green = st(|s| s.fg = Some(AnsiColor::Named(2)));
        assert_eq!(clean_from("\x1b[0m 1%\r 2%", green), "\x1b[0m 2%");
        assert_eq!(clean_from("x\r y", green), " y");
        // A sequence cut off by the end of the text is not kept half.
        assert_eq!(clean_output("x\x1b[3"), "x");
        assert_eq!(plain_output("\x1b[31mred\x1b[0m\x1b[2K\n"), "red\n");
        assert!(matches!(plain_output("plain"), Cow::Borrowed(_)));
    }

    /// A style left open at a line's end is put back at the next line's
    /// start, and is what `state` ends as.
    #[test]
    fn carry_lines_makes_each_line_stand_alone() {
        let mut s = AnsiStyle::default();
        assert!(matches!(carry_lines("a\nb\n", &mut s), Cow::Borrowed(_)));
        let got = carry_lines("\x1b[32mone\ntwo\x1b[0m\nthree\n\x1b[1mfour\n", &mut s);
        assert_eq!(got, "\x1b[32mone\n\x1b[32mtwo\x1b[0m\nthree\n\x1b[1mfour\n");
        assert_eq!(s, st(|s| s.bold = true));
        // The next text under the carried style.
        assert_eq!(carry_lines("five\n", &mut s), "\x1b[1mfive\n");
    }
}
