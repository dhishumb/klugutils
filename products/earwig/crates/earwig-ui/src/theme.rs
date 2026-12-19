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

    /// A badge's or chip's background: the tone faintly over `under`
    /// (the panel, a stripe, or a selected row's highlight), as strongly
    /// as its text still reads on it. Text on it uses [`Tone::color`]
    /// (or [`Tone::color_selected`] on a selected row).
    pub fn badge_fill(self, visuals: &Visuals, under: Color32) -> Color32 {
        let text = if under == visuals.selection.bg_fill {
            self.color_selected(visuals)
        } else {
            self.color(visuals)
        };
        tint(under, self.color(visuals), text, visuals.dark_mode)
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

/// `over` mixed into `base` by `t` (0 = base, 1 = over), opaque.
fn mix(base: Color32, over: Color32, t: f32) -> Color32 {
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(
        m(base.r(), over.r()),
        m(base.g(), over.g()),
        m(base.b(), over.b()),
    )
}

/// Relative luminance (WCAG).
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

fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `under` tinted with `tone`, as strongly as `text` still reads on it
/// (4.5:1, WCAG AA), but never more than a faint tint.
fn tint(under: Color32, tone: Color32, text: Color32, dark: bool) -> Color32 {
    let mut t: f32 = if dark { 0.16 } else { 0.12 };
    loop {
        let fill = mix(under, tone, t);
        if t <= 0.04 || contrast_ratio(text, fill) >= 4.6 {
            return fill;
        }
        t -= 0.02;
    }
}

impl Tone {
    /// A faint background in this tone for a chip or highlighted row on
    /// the panel, under text drawn in [`Tone::color`] (the same tint as
    /// [`Tone::badge_fill`] over the panel).
    pub fn fill(self, visuals: &Visuals) -> Color32 {
        self.badge_fill(visuals, visuals.panel_fill)
    }

    /// [`Tone::fill`] for `ui`'s theme.
    pub fn fill_of(self, ui: &Ui) -> Color32 {
        self.fill(ui.visuals())
    }
}

/// The categorical colours (runtime badges, group accents) are the
/// tones: one palette for meaning and for categories.
pub type Hue = Tone;

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        contrast_ratio(a, b)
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

    /// Chips and badges: text on its own fill, and the fill against the
    /// panel (so a chip still reads as a chip).
    #[test]
    fn chips_and_badges_contrast() {
        for visuals in [Visuals::dark(), Visuals::light()] {
            let bg = visuals.panel_fill;
            let pairs = ALL_TONES
                .iter()
                .map(|t| (format!("{t:?}"), t.color(&visuals), t.fill(&visuals)));
            for (name, text, fill) in pairs {
                assert!(
                    contrast(text, fill) >= 4.5 && contrast(text, bg) >= 4.5,
                    "{name} dark={}: {:.2} on its fill {fill:?}, {:.2} on panel",
                    visuals.dark_mode,
                    contrast(text, fill),
                    contrast(text, bg)
                );
                assert!(
                    fill != bg,
                    "{name} dark={}: fill is the panel colour",
                    visuals.dark_mode
                );
            }
        }
    }
}
