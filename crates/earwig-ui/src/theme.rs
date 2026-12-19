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

    fn shade(self, dark: bool, selected: bool) -> Color32 {
        let rgb = Color32::from_rgb;
        match (dark, selected, self) {
            // Dark theme, dark background: light shades.
            (true, false, Tone::Good) => rgb(110, 190, 110),
            (true, false, Tone::Info) => rgb(110, 160, 230),
            (true, false, Tone::Warn) => rgb(230, 160, 60),
            (true, false, Tone::Bad) => rgb(235, 95, 85),
            (true, false, Tone::Muted) => rgb(140, 140, 140),
            // Dark theme, selected row (dark blue): lighter still.
            (true, true, Tone::Good) => rgb(160, 230, 160),
            (true, true, Tone::Info) => rgb(175, 210, 255),
            (true, true, Tone::Warn) => rgb(255, 200, 110),
            (true, true, Tone::Bad) => rgb(255, 150, 140),
            (true, true, Tone::Muted) => rgb(190, 190, 190),
            // Light theme, white background: dark shades (contrast >= 5:1).
            (false, false, Tone::Good) => rgb(20, 120, 45),
            (false, false, Tone::Info) => rgb(25, 95, 185),
            (false, false, Tone::Warn) => rgb(165, 90, 0),
            (false, false, Tone::Bad) => rgb(190, 30, 30),
            (false, false, Tone::Muted) => rgb(105, 105, 105),
            // Light theme, selected row (light blue): darker still.
            (false, true, Tone::Good) => rgb(10, 85, 30),
            (false, true, Tone::Info) => rgb(10, 55, 135),
            (false, true, Tone::Warn) => rgb(115, 60, 0),
            (false, true, Tone::Bad) => rgb(145, 10, 10),
            (false, true, Tone::Muted) => rgb(60, 60, 60),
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

/// The panel tinted with `text`, as strongly as text in that colour still
/// reads on it (4.5:1, WCAG AA).
fn chip_fill(visuals: &Visuals, text: Color32) -> Color32 {
    let bg = visuals.panel_fill;
    let mut t: f32 = if visuals.dark_mode { 0.2 } else { 0.14 };
    loop {
        let fill = mix(bg, text, t);
        if t <= 0.04 || contrast_ratio(text, fill) >= 4.6 {
            return fill;
        }
        t -= 0.02;
    }
}

impl Tone {
    /// A faint background in this tone for a chip or highlighted row,
    /// under text drawn in [`Tone::color`].
    pub fn fill(self, visuals: &Visuals) -> Color32 {
        chip_fill(visuals, self.color(visuals))
    }

    /// [`Tone::fill`] for `ui`'s theme.
    pub fn fill_of(self, ui: &Ui) -> Color32 {
        self.fill(ui.visuals())
    }
}

/// A small categorical palette (runtime badges, group accents): colours
/// that only need to differ from each other, each readable on the panel
/// and on its own [`Hue::fill`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hue {
    Blue,
    Green,
    Amber,
    Red,
    Purple,
    Teal,
    Pink,
    Gray,
}

impl Hue {
    pub const ALL: [Hue; 8] = [
        Hue::Blue,
        Hue::Green,
        Hue::Amber,
        Hue::Red,
        Hue::Purple,
        Hue::Teal,
        Hue::Pink,
        Hue::Gray,
    ];

    /// Text colour on the theme's panel.
    pub fn color(self, visuals: &Visuals) -> Color32 {
        let rgb = Color32::from_rgb;
        match (visuals.dark_mode, self) {
            (true, Hue::Blue) => rgb(125, 175, 245),
            (true, Hue::Green) => rgb(115, 200, 125),
            (true, Hue::Amber) => rgb(230, 170, 75),
            (true, Hue::Red) => rgb(240, 125, 115),
            (true, Hue::Purple) => rgb(190, 155, 245),
            (true, Hue::Teal) => rgb(95, 200, 195),
            (true, Hue::Pink) => rgb(240, 135, 190),
            (true, Hue::Gray) => rgb(165, 165, 165),
            (false, Hue::Blue) => rgb(25, 90, 180),
            (false, Hue::Green) => rgb(20, 112, 45),
            (false, Hue::Amber) => rgb(145, 80, 0),
            (false, Hue::Red) => rgb(175, 35, 35),
            (false, Hue::Purple) => rgb(110, 60, 180),
            (false, Hue::Teal) => rgb(0, 105, 105),
            (false, Hue::Pink) => rgb(165, 35, 105),
            (false, Hue::Gray) => rgb(90, 90, 90),
        }
    }

    /// A faint background for a badge in this hue.
    pub fn fill(self, visuals: &Visuals) -> Color32 {
        chip_fill(visuals, self.color(visuals))
    }

    /// [`Hue::color`] for `ui`'s theme.
    pub fn of(self, ui: &Ui) -> Color32 {
        self.color(ui.visuals())
    }

    /// [`Hue::fill`] for `ui`'s theme.
    pub fn fill_of(self, ui: &Ui) -> Color32 {
        self.fill(ui.visuals())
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
            for t in [Tone::Good, Tone::Info, Tone::Warn, Tone::Bad, Tone::Muted] {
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
            }
        }
    }

    /// Chips and badges: text on its own fill, and the fill against the
    /// panel (so a chip still reads as a chip).
    #[test]
    fn chips_and_badges_contrast() {
        for visuals in [Visuals::dark(), Visuals::light()] {
            let bg = visuals.panel_fill;
            let pairs = Hue::ALL
                .iter()
                .map(|h| (format!("{h:?}"), h.color(&visuals), h.fill(&visuals)))
                .chain(
                    [Tone::Good, Tone::Info, Tone::Warn, Tone::Bad]
                        .iter()
                        .map(|t| (format!("{t:?}"), t.color(&visuals), t.fill(&visuals))),
                );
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
