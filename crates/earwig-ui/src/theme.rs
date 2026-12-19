//! Colours that read on both egui themes.
//!
//! Widgets ask for a [`Tone`] (what a colour means) and get the shade for
//! the current theme: light shades for dark mode, dark ones for light
//! mode, and stronger ones on a selected (highlighted) table row.

use egui::{Color32, Ui, Visuals};

/// What a coloured piece of text means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Success, open, healthy (2xx, established, INFO).
    Good,
    /// Neutral information, protocols (3xx, HTTP kinds, notices).
    Info,
    /// Needs attention (4xx, WARN, AWS services, reduced mode).
    Warn,
    /// Failure (5xx, ERROR, export failed).
    Bad,
    /// De-emphasised (closed, DEBUG, waiting).
    Muted,
    /// Accent hues for categories that are neither good nor bad (HTTP
    /// methods, directions, kinds of service, runtimes).
    Purple,
    Teal,
    Pink,
}

/// Every tone, for tests and legends.
pub const ALL_TONES: [Tone; 8] = [
    Tone::Good,
    Tone::Info,
    Tone::Warn,
    Tone::Bad,
    Tone::Muted,
    Tone::Purple,
    Tone::Teal,
    Tone::Pink,
];

/// How strongly a badge's background is tinted with its tone.
const BADGE_ALPHA_DARK: f32 = 0.11;
const BADGE_ALPHA_LIGHT: f32 = 0.09;

/// `top` over `bottom` at `alpha`.
fn blend(bottom: Color32, top: Color32, alpha: f32) -> Color32 {
    let mix = |b: u8, t: u8| (f32::from(b) * (1.0 - alpha) + f32::from(t) * alpha).round() as u8;
    Color32::from_rgb(
        mix(bottom.r(), top.r()),
        mix(bottom.g(), top.g()),
        mix(bottom.b(), top.b()),
    )
}

impl Tone {
    /// The colour on the theme's normal background.
    pub fn color(self, visuals: &Visuals) -> Color32 {
        self.shade(visuals.dark_mode, false)
    }

    /// The colour on a selected row (egui's selection background).
    pub fn color_selected(self, visuals: &Visuals) -> Color32 {
        self.shade(visuals.dark_mode, true)
    }

    /// The colour for `ui`'s theme.
    pub fn of(self, ui: &Ui) -> Color32 {
        self.color(ui.visuals())
    }

    /// A badge's background: the tone faintly over `under` (the panel,
    /// or a selected row's highlight). Text on it uses [`Tone::color`]
    /// (or [`Tone::color_selected`] on a selected row).
    pub fn badge_fill(self, visuals: &Visuals, under: Color32) -> Color32 {
        let alpha = if visuals.dark_mode {
            BADGE_ALPHA_DARK
        } else {
            BADGE_ALPHA_LIGHT
        };
        blend(under, self.color(visuals), alpha)
    }

    fn shade(self, dark: bool, selected: bool) -> Color32 {
        let rgb = Color32::from_rgb;
        match (dark, selected, self) {
            // Dark theme, dark background: light shades.
            (true, false, Tone::Good) => rgb(110, 190, 110),
            (true, false, Tone::Info) => rgb(110, 160, 230),
            (true, false, Tone::Warn) => rgb(230, 160, 60),
            (true, false, Tone::Bad) => rgb(235, 95, 85),
            (true, false, Tone::Muted) => rgb(140, 140, 140),
            (true, false, Tone::Purple) => rgb(190, 150, 245),
            (true, false, Tone::Teal) => rgb(80, 200, 190),
            (true, false, Tone::Pink) => rgb(240, 135, 195),
            // Dark theme, selected row (dark blue): lighter still.
            (true, true, Tone::Good) => rgb(160, 230, 160),
            (true, true, Tone::Info) => rgb(175, 210, 255),
            (true, true, Tone::Warn) => rgb(255, 200, 110),
            (true, true, Tone::Bad) => rgb(255, 150, 140),
            (true, true, Tone::Muted) => rgb(190, 190, 190),
            (true, true, Tone::Purple) => rgb(225, 205, 255),
            (true, true, Tone::Teal) => rgb(160, 240, 230),
            (true, true, Tone::Pink) => rgb(255, 190, 225),
            // Light theme, white background: dark shades (contrast >= 5:1).
            (false, false, Tone::Good) => rgb(20, 120, 45),
            (false, false, Tone::Info) => rgb(25, 95, 185),
            (false, false, Tone::Warn) => rgb(150, 82, 0),
            (false, false, Tone::Bad) => rgb(190, 30, 30),
            (false, false, Tone::Muted) => rgb(105, 105, 105),
            (false, false, Tone::Purple) => rgb(120, 55, 180),
            (false, false, Tone::Teal) => rgb(0, 115, 110),
            (false, false, Tone::Pink) => rgb(170, 35, 105),
            // Light theme, selected row (light blue): darker still.
            (false, true, Tone::Good) => rgb(10, 85, 30),
            (false, true, Tone::Info) => rgb(10, 55, 135),
            (false, true, Tone::Warn) => rgb(115, 60, 0),
            (false, true, Tone::Bad) => rgb(145, 10, 10),
            (false, true, Tone::Muted) => rgb(60, 60, 60),
            (false, true, Tone::Purple) => rgb(75, 20, 125),
            (false, true, Tone::Teal) => rgb(0, 75, 70),
            (false, true, Tone::Pink) => rgb(120, 10, 70),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn tones_contrast_with_their_backgrounds() {
        for visuals in [Visuals::dark(), Visuals::light()] {
            let bg = visuals.panel_fill;
            // `faint_bg_color` is a premultiplied overlay (often additive,
            // alpha 0): the stripe is what it makes of the panel.
            let f = visuals.faint_bg_color;
            let over = |b: u8, c: u8| {
                let keep = 1.0 - f32::from(f.a()) / 255.0;
                (f32::from(b) * keep + f32::from(c)).round().min(255.0) as u8
            };
            let stripe = Color32::from_rgb(
                over(bg.r(), f.r()),
                over(bg.g(), f.g()),
                over(bg.b(), f.b()),
            );
            let sel = visuals.selection.bg_fill;
            for t in ALL_TONES {
                let c = t.color(&visuals);
                // WCAG AA for normal text is 4.5; muted text may be a little
                // fainter on purpose.
                let min = if t == Tone::Muted { 3.5 } else { 4.5 };
                assert!(
                    contrast(c, bg) >= min && contrast(c, stripe) >= min * 0.9,
                    "{t:?} dark={} {c:?}: {:.2} on panel {bg:?}, {:.2} on stripe {stripe:?}",
                    visuals.dark_mode,
                    contrast(c, bg),
                    contrast(c, stripe)
                );
                let s = t.color_selected(&visuals);
                assert!(
                    contrast(s, sel) >= 3.0,
                    "{t:?} dark={} selected {s:?} on {sel:?}: {:.2}",
                    visuals.dark_mode,
                    contrast(s, sel)
                );
                // Badges: the text on its tinted background, on the panel,
                // a stripe, and a selected row.
                for (under, text, min) in [(bg, c, min), (stripe, c, min * 0.9), (sel, s, 3.0)] {
                    let fill = t.badge_fill(&visuals, under);
                    assert!(
                        contrast(text, fill) >= min,
                        "{t:?} dark={} badge {text:?} on {fill:?}: {:.2}",
                        visuals.dark_mode,
                        contrast(text, fill)
                    );
                }
            }
        }
    }
}
