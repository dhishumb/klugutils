// ply_term::Color → RGB triples.
//
// First 16 entries are the ANSI 16-color palette in a One-Dark-ish scheme.
// 16..232 are the xterm 6×6×6 RGB cube. 232..256 are the 24-step grayscale ramp.

/// Resolved palette used by the renderer this frame. The first six entries are
/// user-themable via `~/.ply/config.toml`; the rest hold ply's chrome
/// (palette + finder overlays) and stay fixed for now.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub cursor: [u8; 3],
    pub selection: [u8; 3],
    pub border_active: [u8; 3],
    pub border_inactive: [u8; 3],

    pub palette_bg: [u8; 3],
    pub palette_fg: [u8; 3],
    pub palette_error_fg: [u8; 3],
    pub finder_bg: [u8; 3],
    pub finder_fg: [u8; 3],
    pub finder_select_bg: [u8; 3],

    pub bg_opacity: f32,

    /// 16-entry ANSI palette (used by `Color::Named` and low end of `Color::Indexed`).
    pub ansi: [[u8; 3]; 16],
}

impl Default for ThemeColors {
    fn default() -> Self {
        // Plyterm signature theme — keep in sync with `ply_config::PLY_PRESET`
        // and `ply_config::Config::default()`. The canvas is the sunken
        // slate `#21222c`; popup cards sit one shade *lighter* to feel
        // elevated above the canvas. Selection highlights are the orange
        // ember (ties cursor + border + selection together).
        Self {
            fg: [0xf8, 0xf8, 0xf2],
            bg: [0x21, 0x22, 0x2c],
            cursor: [0xff, 0x9e, 0x64],
            selection: [0xff, 0x9e, 0x64],
            border_active: [0xff, 0x9e, 0x64],
            border_inactive: [0x29, 0x2e, 0x42],
            palette_bg: [0x2a, 0x2c, 0x38], // elevated card bg
            palette_fg: [0xf8, 0xf8, 0xf2],
            palette_error_fg: [0xf7, 0x76, 0x8e], // coral red (PLY_ANSI[1])
            finder_bg: [0x2a, 0x2c, 0x38],
            finder_fg: [0xf8, 0xf8, 0xf2],
            finder_select_bg: [0xff, 0x9e, 0x64], // orange ember highlight
            bg_opacity: 0.92,
            ansi: ply_config::PLY_ANSI,
        }
    }
}

impl From<&ply_config::Theme> for ThemeColors {
    fn from(t: &ply_config::Theme) -> Self {
        Self {
            fg: t.fg,
            bg: t.bg,
            cursor: t.cursor,
            selection: t.selection,
            border_active: t.border_active,
            border_inactive: t.border_inactive,
            // Popup selection bar follows the theme's accent so every
            // theme's overlays match its borders and cursor.
            finder_select_bg: t.border_active,
            bg_opacity: t.bg_opacity,
            ansi: t.ansi,
            ..ThemeColors::default()
        }
    }
}

const CUBE_STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];

pub fn ansi_indexed(idx: u8, theme: &ThemeColors) -> [u8; 3] {
    if (idx as usize) < theme.ansi.len() {
        theme.ansi[idx as usize]
    } else if idx >= 232 {
        let g = 8 + (idx - 232) * 10;
        [g, g, g]
    } else {
        let n = idx - 16;
        let r = CUBE_STEPS[(n / 36) as usize];
        let g = CUBE_STEPS[((n / 6) % 6) as usize];
        let b = CUBE_STEPS[(n % 6) as usize];
        [r, g, b]
    }
}

pub fn term_color_to_rgb(c: ply_term::Color, default_is_fg: bool, theme: &ThemeColors) -> [u8; 3] {
    match c {
        ply_term::Color::Default => {
            if default_is_fg {
                theme.fg
            } else {
                theme.bg
            }
        }
        ply_term::Color::Named(n) => ansi_indexed(n.ansi_idx(), theme),
        ply_term::Color::Indexed(n) => ansi_indexed(n, theme),
        ply_term::Color::Rgb(r, g, b) => [r, g, b],
    }
}

/// Resolve a cell's fg/bg into final RGB, honoring `inverse` and `faint`.
///
/// **Bold** is intentionally NOT used here to brighten the foreground — the
/// renderer already asks cosmic-text for the bold *weight*, and brightening
/// on top of that double-counts (white turns to "more white", reds blow out,
/// and the user-picked color isn't honored). This matches what xterm-256
/// terminals do when `boldIsBright: false` (the modern default).
///
/// **Faint** (SGR 2) blends the fg toward the bg by ~50%, which is how
/// `zsh-autosuggestions`, `fish_pager`, and similar "dim" plugins render
/// their hint text. Without this, those cells came through full-bright and
/// looked identical to the real input.
pub fn resolve_fg_bg(cell: &ply_term::Cell, theme: &ThemeColors) -> ([u8; 3], [u8; 3]) {
    let mut fg = term_color_to_rgb(cell.fg(), true, theme);
    let bg = term_color_to_rgb(cell.bg(), false, theme);
    // Read once: this runs per cell per frame.
    static DIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let dial = *DIAL.get_or_init(|| std::env::var_os("PLY_DIAL_BACK").is_some());
    if cell.faint() && !dial {
        fg = blend(fg, bg, 0.55);
    }
    if cell.inverse() { (bg, fg) } else { (fg, bg) }
}

/// Linear interpolation between two RGB triples. `t=0` → `a`, `t=1` → `b`.
fn blend(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let lerp = |x: u8, y: u8| -> u8 {
        let xf = x as f32;
        let yf = y as f32;
        (xf + (yf - xf) * t).clamp(0.0, 255.0) as u8
    };
    [lerp(a[0], b[0]), lerp(a[1], b[1]), lerp(a[2], b[2])]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_term::Term;

    #[test]
    fn basic_ansi_fg_resolves_to_distinct_palette_entries() {
        // Mirrors the failing `echo -e "\033[31mRED \033[32mGREEN ..."` row.
        // Pixel-sampling the broken screenshot showed every word in #ff5555;
        // this pins each letter to its own Dracula palette entry so the
        // regression can't sneak back.
        let mut t = Term::new(1, 8);
        t.feed(b"\x1b[31mR\x1b[32mG\x1b[33mY\x1b[34mB\x1b[35mM\x1b[36mC\x1b[0m");
        let theme = ThemeColors::default();
        let expect = [
            theme.ansi[1], // red
            theme.ansi[2], // green
            theme.ansi[3], // yellow
            theme.ansi[4], // blue
            theme.ansi[5], // magenta
            theme.ansi[6], // cyan
        ];
        for (col, want) in expect.iter().enumerate() {
            let cell = t.cell(0, col as u16).unwrap();
            let (fg, _bg) = resolve_fg_bg(cell, &theme);
            assert_eq!(fg, *want, "col {col} expected {want:?} got {fg:?}");
        }
    }
}
