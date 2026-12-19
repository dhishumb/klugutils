//! Monospaced text for the sheet: glyphs rasterised by fontdue from a
//! font file, blended into a client-side ARGB buffer. No fontconfig or
//! freetype is linked; `fc-match` is run once to find the font file (and
//! once more per character the font lacks, to find one that has it).
//!
//! Both caches follow the age rule (`tatami_core::idle`): a glyph or a
//! fallback font unused for a day is released by `sweep`, and each has a
//! cap (`GLYPH_CAP`, `FALLBACK_CAP`), past which the least recently used
//! goes. A glyph released and drawn again is rasterised again, the same
//! pixels in the same call: nothing on screen changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use fontdue::{Font, FontSettings};
use tatami_core::idle;

/// Glyphs kept at most. One sheet draws a few hundred; window titles in
/// other scripts bring more.
const GLYPH_CAP: usize = 2048;
/// Fallback fonts kept at most, besides the main one. One for a script
/// can be tens of megabytes parsed (a CJK font).
const FALLBACK_CAP: usize = 4;

struct Glyph {
    w: usize,
    h: usize,
    /// Offset of the bitmap's top-left from the cell's top-left.
    dx: i32,
    dy: i32,
    coverage: Vec<u8>,
    used: Instant,
}

struct Face {
    path: PathBuf,
    font: Font,
    /// Last rasterised from (the main font, `fonts[0]`, is never released).
    used: Instant,
}

pub(crate) struct Type {
    fonts: Vec<Face>,
    px: f32,
    pub cell_w: usize,
    pub line_h: usize,
    ascent: i32,
    glyphs: HashMap<char, Glyph>,
    glyph_cap: usize,
    /// What a draw stamps on what it uses (`at`).
    now: Instant,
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
        let now = Instant::now();
        Some(Self {
            px,
            cell_w,
            line_h: (lm.ascent - lm.descent + lm.line_gap).ceil().max(1.0) as usize,
            ascent: lm.ascent.ceil() as i32,
            fonts: vec![Face {
                path,
                font,
                used: now,
            }],
            glyphs: HashMap::new(),
            glyph_cap: GLYPH_CAP,
            now,
        })
    }

    /// The time the draws that follow are stamped with.
    pub fn at(&mut self, now: Instant) {
        self.now = now;
    }

    /// Release the glyphs and fallback fonts unused for a day. What is
    /// in an image already drawn stays drawn.
    pub fn sweep(&mut self, now: Instant) {
        let (glyphs, fonts) = (self.glyphs.len(), self.fonts.len());
        self.glyphs.retain(|_, g| !idle::unused(g.used, now));
        if self.glyphs.len() < glyphs {
            self.glyphs.shrink_to_fit();
        }
        let mut i = 0;
        self.fonts.retain(|f| {
            i += 1;
            i == 1 || !idle::unused(f.used, now)
        });
        if (glyphs, fonts) != (self.glyphs.len(), self.fonts.len()) {
            tracing::debug!(
                glyphs = glyphs - self.glyphs.len(),
                fonts = fonts - self.fonts.len(),
                "sheet text: unused for a day, released"
            );
        }
    }

    /// The font that draws `c`: the first loaded one that has it, else
    /// whatever fontconfig says has it, else the main font's blank box.
    fn font_for(&mut self, c: char) -> usize {
        if let Some(i) = self.fonts.iter().position(|f| f.font.has_glyph(c)) {
            self.fonts[i].used = self.now;
            return i;
        }
        let found = fc_match(&format!("monospace:charset={:x}", c as u32))
            .filter(|p| !self.fonts.iter().any(|f| f.path == *p))
            .and_then(|p| load(&p).map(|f| (p, f)))
            .filter(|(_, f)| f.has_glyph(c));
        match found {
            Some((path, font)) => self.add_fallback(path, font),
            None => 0,
        }
    }

    /// Keep a fallback font, making room past `FALLBACK_CAP` by letting
    /// the least recently used one go. Its index.
    fn add_fallback(&mut self, path: PathBuf, font: Font) -> usize {
        if self.fonts.len() > FALLBACK_CAP
            && let Some(i) = (1..self.fonts.len()).min_by_key(|&i| self.fonts[i].used)
        {
            self.fonts.remove(i);
        }
        self.fonts.push(Face {
            path,
            font,
            used: self.now,
        });
        self.fonts.len() - 1
    }

    fn glyph(&mut self, c: char) -> &Glyph {
        if !self.glyphs.contains_key(&c) {
            if self.glyphs.len() >= self.glyph_cap
                && let Some(old) = self
                    .glyphs
                    .iter()
                    .min_by_key(|(_, g)| g.used)
                    .map(|(&k, _)| k)
            {
                self.glyphs.remove(&old);
            }
            let i = self.font_for(c);
            let (m, coverage) = self.fonts[i].font.rasterize(c, self.px);
            let g = Glyph {
                w: m.width,
                h: m.height,
                dx: m.xmin,
                dy: self.ascent - m.ymin - m.height as i32,
                coverage,
                used: self.now,
            };
            self.glyphs.insert(c, g);
        }
        let g = self.glyphs.get_mut(&c).expect("just inserted");
        g.used = self.now;
        g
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

    /// `c` drawn alone into a fresh cell.
    fn cell(t: &mut Type, c: char) -> Vec<u8> {
        let (w, h) = (t.cell_w, t.line_h);
        let mut buf = vec![0u8; 4 * w * h];
        t.draw(&mut buf, w, 0, 0, c, [255, 255, 255]);
        buf
    }

    fn cached(t: &Type) -> Vec<char> {
        let mut v: Vec<char> = t.glyphs.keys().copied().collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn glyphs_unused_for_a_day_are_released_and_drawn_the_same_again() {
        let Some(mut t) = Type::system(16.0) else {
            return;
        };
        let t0 = Instant::now();
        t.at(t0);
        let a = cell(&mut t, 'A');
        let b = cell(&mut t, 'B');
        // `A` is used again an hour before the sweep; `B` is not.
        t.at(t0 + idle::UNUSED_FOR - idle::SWEEP_EVERY);
        cell(&mut t, 'A');
        t.sweep(t0 + idle::UNUSED_FOR);
        assert_eq!(cached(&t), ['A']);
        // Drawn again, the released glyph is the same pixels.
        assert_eq!(cell(&mut t, 'B'), b);
        assert_eq!(cell(&mut t, 'A'), a);
        assert_eq!(cached(&t), ['A', 'B']);
    }

    #[test]
    fn the_glyph_cache_keeps_the_most_recently_used_up_to_its_cap() {
        let Some(mut t) = Type::system(16.0) else {
            return;
        };
        t.glyph_cap = 8;
        let t0 = Instant::now();
        let letters: Vec<char> = ('a'..='z').collect();
        for (i, &c) in letters.iter().enumerate() {
            t.at(t0 + std::time::Duration::from_secs(i as u64));
            cell(&mut t, c);
            assert!(t.glyphs.len() <= 8);
        }
        assert_eq!(cached(&t), letters[letters.len() - 8..]);
    }

    #[test]
    fn a_fallback_font_unused_for_a_day_is_released_and_the_main_one_never() {
        let Some(mut t) = Type::system(16.0) else {
            return;
        };
        let t0 = Instant::now();
        let main = t.fonts[0].path.clone();
        // Stand-ins for fallback fonts: the main font file again.
        let face = || load(&main).unwrap();
        t.at(t0);
        t.add_fallback(main.clone(), face());
        t.at(t0 + idle::SWEEP_EVERY);
        t.add_fallback(main.clone(), face());
        t.sweep(t0 + idle::UNUSED_FOR);
        assert_eq!(t.fonts.len(), 2, "the main font and the newer fallback");
        assert_eq!(t.fonts[1].used, t0 + idle::SWEEP_EVERY);
        t.sweep(t0 + 10 * idle::UNUSED_FOR);
        assert_eq!(t.fonts.len(), 1, "the main font stays");
        // At most `FALLBACK_CAP` fallbacks, the oldest going first.
        for i in 0..(FALLBACK_CAP + 3) {
            t.at(t0 + std::time::Duration::from_secs(i as u64));
            t.add_fallback(main.clone(), face());
        }
        assert_eq!(t.fonts.len(), 1 + FALLBACK_CAP);
        assert_eq!(t.fonts[1].used, t0 + std::time::Duration::from_secs(3));
    }
}
