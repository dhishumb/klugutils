//! Monospaced text for the sheet: glyphs rasterised by fontdue from a
//! font file, blended into a client-side ARGB buffer. No fontconfig or
//! freetype is linked; `fc-match` is run once to find the font file (and
//! once more per character the font lacks, to find one that has it).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use fontdue::{Font, FontSettings};

struct Glyph {
    w: usize,
    h: usize,
    /// Offset of the bitmap's top-left from the cell's top-left.
    dx: i32,
    dy: i32,
    coverage: Vec<u8>,
}

pub(crate) struct Type {
    fonts: Vec<(PathBuf, Font)>,
    px: f32,
    pub cell_w: usize,
    pub line_h: usize,
    ascent: i32,
    glyphs: HashMap<char, Glyph>,
}

fn fc_match(pattern: &str) -> Option<PathBuf> {
    let out = Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !path.trim().is_empty()).then(|| PathBuf::from(path.trim()))
}

fn load(path: &PathBuf) -> Option<Font> {
    let bytes = std::fs::read(path).ok()?;
    Font::from_bytes(bytes, FontSettings::default()).ok()
}

impl Type {
    /// The system's monospace font at `px` pixels; `None` when there is
    /// no usable font (the sheet is then simply not drawn).
    pub fn system(px: f32) -> Option<Self> {
        let path = fc_match("monospace").or_else(|| {
            [
                "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
                "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
                "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.exists())
        })?;
        let font = load(&path)?;
        let lm = font.horizontal_line_metrics(px)?;
        let cell_w = font.metrics('M', px).advance_width.ceil().max(1.0) as usize;
        Some(Self {
            px,
            cell_w,
            line_h: (lm.ascent - lm.descent + lm.line_gap).ceil().max(1.0) as usize,
            ascent: lm.ascent.ceil() as i32,
            fonts: vec![(path, font)],
            glyphs: HashMap::new(),
        })
    }

    /// The font that draws `c`: the first loaded one that has it, else
    /// whatever fontconfig says has it, else the main font's blank box.
    fn font_for(&mut self, c: char) -> usize {
        if let Some(i) = self.fonts.iter().position(|(_, f)| f.has_glyph(c)) {
            return i;
        }
        let found = fc_match(&format!("monospace:charset={:x}", c as u32))
            .filter(|p| !self.fonts.iter().any(|(q, _)| q == p))
            .and_then(|p| load(&p).map(|f| (p, f)))
            .filter(|(_, f)| f.has_glyph(c));
        match found {
            Some(f) => {
                self.fonts.push(f);
                self.fonts.len() - 1
            }
            None => 0,
        }
    }

    fn glyph(&mut self, c: char) -> &Glyph {
        if !self.glyphs.contains_key(&c) {
            let i = self.font_for(c);
            let (m, coverage) = self.fonts[i].1.rasterize(c, self.px);
            let g = Glyph {
                w: m.width,
                h: m.height,
                dx: m.xmin,
                dy: self.ascent - m.ymin - m.height as i32,
                coverage,
            };
            self.glyphs.insert(c, g);
        }
        &self.glyphs[&c]
    }

    /// Blend `c` in `rgb` over a premultiplied BGRA buffer `stride`
    /// pixels wide, its cell's top-left at (`x`, `y`).
    pub fn draw(
        &mut self,
        buf: &mut [u8],
        stride: usize,
        x: usize,
        y: usize,
        c: char,
        rgb: [u8; 3],
    ) {
        if c == ' ' {
            return;
        }
        let rows = buf.len() / (4 * stride.max(1));
        let g = self.glyph(c);
        for gy in 0..g.h {
            let py = y as i32 + g.dy + gy as i32;
            if py < 0 || py as usize >= rows {
                continue;
            }
            for gx in 0..g.w {
                let px = x as i32 + g.dx + gx as i32;
                let a = u32::from(g.coverage[gy * g.w + gx]);
                if a == 0 || px < 0 || px as usize >= stride {
                    continue;
                }
                let at = 4 * (py as usize * stride + px as usize);
                // Server byte order B, G, R, A; premultiplied "over".
                for (i, src) in [rgb[2], rgb[1], rgb[0], 255].into_iter().enumerate() {
                    let dst = u32::from(buf[at + i]);
                    buf[at + i] = ((u32::from(src) * a + dst * (255 - a)) / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glyph_lands_inside_its_cell_and_blends_over_the_background() {
        // Needs a system font; a machine without one has no sheet either.
        let Some(mut t) = Type::system(16.0) else {
            return;
        };
        assert!(t.cell_w > 4 && t.line_h >= 16);
        let (w, h) = (t.cell_w * 3, t.line_h);
        let mut buf = vec![0u8; 4 * w * h];
        t.draw(&mut buf, w, t.cell_w, 0, 'M', [255, 255, 255]);
        let lit =
            |x0: usize, x1: usize| (0..h).any(|y| (x0..x1).any(|x| buf[4 * (y * w + x) + 3] > 0));
        assert!(lit(t.cell_w, 2 * t.cell_w), "the glyph was drawn");
        assert!(
            !lit(0, t.cell_w.saturating_sub(1)),
            "nothing left of its cell"
        );
        // A space draws nothing, and an edge glyph does not write out of bounds.
        let before = buf.clone();
        t.draw(&mut buf, w, 0, 0, ' ', [255, 0, 0]);
        assert_eq!(buf, before);
        t.draw(&mut buf, w, w - 2, h - 2, 'W', [255, 0, 0]);
    }
}
