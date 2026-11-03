//! Colour themes for the chrome (tab bar, status bar, completion, keyhint, prompts,
//! messages) and the hint labels: `colors.theme` names one of [`THEMES`].
//!
//! Every colour the chrome draws is a qutebrowser `colors.*` setting, resolved in this
//! order ([`resolve`], [`colors`]): a value the user set (config.toml, autoconfig.toml,
//! `:set`, `:set -t`) wins; otherwise the active theme's; otherwise the setting's default.
//! Each theme sets every key in [`CHROME_KEYS`], so the defaults only show through for a
//! theme that is not found. The few colours qutebrowser has no setting for (pane borders,
//! a discarded tab's title, the hovered completion row, caret mode's key help, the
//! `[y/n]` after a question, the gap behind the web view) are [`Extra`]s of the theme,
//! and the `ermine://` pages take
//! [`PageColors`]. `ermine` is the look Ermine had before themes, colour for colour.
//!
//! Pure: the shell resolves a palette from the config when it changes, never per frame.

use crate::config::{self, Config, Value};

/// A parsed colour: red, green, blue, alpha.
pub type Rgba = [u8; 4];

/// The theme `colors.theme` falls back to (and its default).
pub const DEFAULT: &str = "ermine";

/// One theme: `colors` holds `:set` text for every key in [`CHROME_KEYS`].
#[derive(Debug)]
pub struct Theme {
    pub name: &'static str,
    /// The name as shown on `ermine://themes`.
    pub label: &'static str,
    /// One line about it.
    pub about: &'static str,
    pub colors: &'static [(&'static str, &'static str)],
    pub extra: Extra,
    /// The `ermine://` pages' colours; `None` keeps their own light and dark styles.
    pub page: Option<PageColors>,
}

/// The chrome's colours that no `colors.*` setting names.
#[derive(Debug)]
pub struct Extra {
    /// The border around the focused pane of a tab with several.
    pub pane_focused: &'static str,
    /// The border around its other panes.
    pub pane_unfocused: &'static str,
    /// A discarded tab's title in the tab bar.
    pub discarded: &'static str,
    /// The completion row under the mouse.
    pub hover: &'static str,
    /// Caret mode's key help next to the mode.
    pub caret_help: &'static str,
    /// `[y/n]` / `[Enter]` after a question in the statusbar.
    pub prompt_hint: &'static str,
    /// What shows between the chrome and the web view while the view catches up (the
    /// completion opening, a resize); `None` keeps the renderer's grey.
    pub gap: Option<&'static str>,
}

/// The `ermine://` pages' colours, as CSS variables ([`page_css`]).
#[derive(Debug)]
pub struct PageColors {
    pub bg: &'static str,
    pub fg: &'static str,
    /// Secondary text (descriptions, URLs, counts).
    pub muted: &'static str,
    /// Links and highlights.
    pub accent: &'static str,
    /// Raised surfaces: code, inputs, tiles.
    pub panel: &'static str,
    pub border: &'static str,
}

impl Theme {
    /// The theme's `:set` text for `key`.
    pub fn get(&self, key: &str) -> Option<&'static str> {
        self.colors.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    /// The theme's own colour for `key` (no user values), for previews.
    pub fn color(&self, key: &str) -> Option<Rgba> {
        value_colors(&theme_value(self, key)?)?.first().copied()
    }
}

/// The theme names, in [`THEMES`] order (the allowed values of `colors.theme`).
pub fn names() -> impl Iterator<Item = &'static str> {
    THEMES.iter().map(|t| t.name)
}

pub fn get(name: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.name == name)
}

/// The theme `colors.theme` names (`ermine` for a name no theme has).
pub fn active(config: &Config) -> &'static Theme {
    get(&config.get_string("colors.theme")).unwrap_or(&THEMES[0])
}

/// The value in effect for the colour setting `key`: the user's, else the active theme's,
/// else the default.
pub fn resolve(config: &Config, key: &str) -> Value {
    if let Some(v) = config.user_value(key) {
        return v.clone();
    }
    theme_value(active(config), key).unwrap_or_else(|| config.get(key))
}

/// [`resolve`] as text (the first colour of a list), for CSS.
pub fn resolve_str(config: &Config, key: &str) -> String {
    match resolve(config, key) {
        Value::Str(s) => s,
        Value::List(l) => l.first().map(|v| v.to_string()).unwrap_or_default(),
        other => other.to_string(),
    }
}

/// The colours of `key` (one, or one per entry of a list such as
/// `colors.completion.fg`), in resolution order: a value that does not parse as colours
/// (`hsv(...)`, a typo) gives way to the theme's, then to the default.
pub fn colors(config: &Config, key: &str) -> Vec<Rgba> {
    let theme = theme_value(active(config), key);
    config
        .user_value(key)
        .and_then(value_colors)
        .or_else(|| theme.as_ref().and_then(value_colors))
        .or_else(|| value_colors(&config.get(key)))
        .unwrap_or_else(|| vec![[0, 0, 0, 255]])
}

/// The first of [`colors`].
pub fn color(config: &Config, key: &str) -> Rgba {
    colors(config, key)[0]
}

fn theme_value(theme: &Theme, key: &str) -> Option<Value> {
    let text = theme.get(key)?;
    let spec = config::spec(key)?;
    Some(config::parse_value(spec, text).unwrap_or_else(|_| Value::Str(text.into())))
}

fn value_colors(v: &Value) -> Option<Vec<Rgba>> {
    let out: Option<Vec<Rgba>> = match v {
        Value::Str(s) => Some(vec![parse_color(s)?]),
        Value::List(l) => l.iter().map(|v| parse_color(v.as_str()?)).collect(),
        _ => None,
    };
    out.filter(|c| !c.is_empty())
}

/// Whether text should be dark on `c` (by its luminance).
pub fn is_light(c: Rgba) -> bool {
    0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32 >= 128.0
}

/// `#rrggbb` (or `rgba(...)` when not opaque), for CSS.
pub fn css(c: Rgba) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!(
            "rgba({}, {}, {}, {:.3})",
            c[0],
            c[1],
            c[2],
            c[3] as f32 / 255.0
        )
    }
}

/// The active theme's page colours as CSS custom properties (`:root{--bg:...}`), `None`
/// for a theme that leaves the pages their own light and dark styles (`ermine`).
pub fn page_css(config: &Config) -> Option<String> {
    let p = active(config).page.as_ref()?;
    // Form controls and scrollbars follow too.
    let scheme = match parse_color(p.bg) {
        Some(bg) if is_light(bg) => "light",
        _ => "dark",
    };
    Some(format!(
        ":root{{color-scheme:{scheme};--bg:{};--fg:{};--muted:{};--accent:{};--panel:{};\
         --border:{}}}",
        p.bg, p.fg, p.muted, p.accent, p.panel, p.border
    ))
}

/// A qutebrowser colour string: `#rgb`, `#rrggbb`, `#aarrggbb` (Qt's order),
/// `rgb(r, g, b)`, `rgba(r, g, b, a)` (channels 0-255 or percentages; alpha also 0.0-1.0),
/// an SVG colour name or `transparent`. A Qt gradient (`qlineargradient(...)`) gives its
/// first stop's colour. `None` for anything else (`hsv(...)`).
pub fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    if ["qlineargradient(", "qradialgradient(", "qconicalgradient("]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        let after = s[lower.find("stop:")? + 5..].trim_start();
        let rest = after.split_once(char::is_whitespace)?.1.trim_start();
        let end = if rest.to_ascii_lowercase().starts_with("rgb") {
            rest.find(')')? + 1
        } else {
            rest.find([',', ')']).unwrap_or(rest.len())
        };
        return parse_color(&rest[..end]);
    }
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = |i: usize, n: usize| u8::from_str_radix(&hex[i..i + n], 16).ok();
        return match hex.len() {
            3 => Some([v(0, 1)? * 17, v(1, 1)? * 17, v(2, 1)? * 17, 255]),
            6 => Some([v(0, 2)?, v(2, 2)?, v(4, 2)?, 255]),
            8 => Some([v(2, 2)?, v(4, 2)?, v(6, 2)?, v(0, 2)?]),
            _ => None,
        };
    }
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'));
    if let Some(inner) = inner {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        let channel = |p: &str| -> Option<u8> {
            match p.strip_suffix('%') {
                Some(pct) => {
                    Some((pct.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8)
                }
                None => p.parse::<u8>().ok(),
            }
        };
        let alpha = |p: &str| -> Option<u8> {
            if p.contains('.') {
                Some((p.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8)
            } else {
                channel(p)
            }
        };
        return match parts.as_slice() {
            [r, g, b] => Some([channel(r)?, channel(g)?, channel(b)?, 255]),
            [r, g, b, a] => Some([channel(r)?, channel(g)?, channel(b)?, alpha(a)?]),
            _ => None,
        };
    }
    let rgb = |v: u32| Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]);
    match lower.as_str() {
        "transparent" => Some([0, 0, 0, 0]),
        "black" => rgb(0x000000),
        "white" => rgb(0xffffff),
        "red" => rgb(0xff0000),
        "green" => rgb(0x008000),
        "lime" => rgb(0x00ff00),
        "blue" => rgb(0x0000ff),
        "yellow" => rgb(0xffff00),
        "aqua" | "cyan" => rgb(0x00ffff),
        "fuchsia" | "magenta" => rgb(0xff00ff),
        "gray" | "grey" => rgb(0x808080),
        "darkgray" | "darkgrey" => rgb(0xa9a9a9),
        "lightgray" | "lightgrey" => rgb(0xd3d3d3),
        "dimgray" | "dimgrey" => rgb(0x696969),
        "silver" => rgb(0xc0c0c0),
        "maroon" => rgb(0x800000),
        "darkred" => rgb(0x8b0000),
        "crimson" => rgb(0xdc143c),
        "navy" => rgb(0x000080),
        "darkblue" => rgb(0x00008b),
        "steelblue" => rgb(0x4682b4),
        "skyblue" => rgb(0x87ceeb),
        "olive" => rgb(0x808000),
        "darkgreen" => rgb(0x006400),
        "seagreen" => rgb(0x2e8b57),
        "darkseagreen" => rgb(0x8fbc8f),
        "teal" => rgb(0x008080),
        "darkslategray" | "darkslategrey" => rgb(0x2f4f4f),
        "orange" => rgb(0xffa500),
        "darkorange" => rgb(0xff8c00),
        "gold" => rgb(0xffd700),
        "purple" => rgb(0x800080),
        "violet" => rgb(0xee82ee),
        "indigo" => rgb(0x4b0082),
        "pink" => rgb(0xffc0cb),
        "brown" => rgb(0xa52a2a),
        _ => None,
    }
}

/// The keys every theme sets: each colour setting the chrome and the hint labels read.
pub const CHROME_KEYS: &[&str] = &[
    "colors.tabs.bar.bg",
    "colors.tabs.odd.fg",
    "colors.tabs.odd.bg",
    "colors.tabs.even.fg",
    "colors.tabs.even.bg",
    "colors.tabs.selected.odd.fg",
    "colors.tabs.selected.odd.bg",
    "colors.tabs.selected.even.fg",
    "colors.tabs.selected.even.bg",
    "colors.tabs.pinned.odd.fg",
    "colors.tabs.pinned.odd.bg",
    "colors.tabs.pinned.even.fg",
    "colors.tabs.pinned.even.bg",
    "colors.tabs.pinned.selected.odd.fg",
    "colors.tabs.pinned.selected.odd.bg",
    "colors.tabs.pinned.selected.even.fg",
    "colors.tabs.pinned.selected.even.bg",
    "colors.statusbar.normal.fg",
    "colors.statusbar.normal.bg",
    "colors.statusbar.insert.fg",
    "colors.statusbar.insert.bg",
    "colors.statusbar.passthrough.fg",
    "colors.statusbar.passthrough.bg",
    "colors.statusbar.private.fg",
    "colors.statusbar.private.bg",
    "colors.statusbar.command.fg",
    "colors.statusbar.command.bg",
    "colors.statusbar.command.private.fg",
    "colors.statusbar.command.private.bg",
    "colors.statusbar.caret.fg",
    "colors.statusbar.caret.bg",
    "colors.statusbar.caret.selection.fg",
    "colors.statusbar.caret.selection.bg",
    "colors.statusbar.url.fg",
    "colors.statusbar.url.success.http.fg",
    "colors.statusbar.url.success.https.fg",
    "colors.completion.fg",
    "colors.completion.odd.bg",
    "colors.completion.even.bg",
    "colors.completion.category.fg",
    "colors.completion.category.bg",
    "colors.completion.category.border.top",
    "colors.completion.category.border.bottom",
    "colors.completion.item.selected.fg",
    "colors.completion.item.selected.bg",
    "colors.completion.item.selected.border.top",
    "colors.completion.item.selected.border.bottom",
    "colors.messages.error.fg",
    "colors.messages.error.bg",
    "colors.messages.error.border",
    "colors.messages.warning.fg",
    "colors.messages.warning.bg",
    "colors.messages.warning.border",
    "colors.messages.info.fg",
    "colors.messages.info.bg",
    "colors.messages.info.border",
    "colors.prompts.fg",
    "colors.prompts.bg",
    "colors.prompts.selected.fg",
    "colors.prompts.selected.bg",
    "colors.keyhint.fg",
    "colors.keyhint.suffix.fg",
    "colors.keyhint.bg",
    "colors.hints.fg",
    "colors.hints.bg",
    "colors.hints.match.fg",
];

pub const THEMES: &[Theme] = &[
    Theme {
        name: "ermine",
        label: "Ermine",
        about: "Ermine's own dark look (the default)",
        colors: &[
            ("colors.tabs.bar.bg", "#1e1e21"),
            ("colors.tabs.odd.fg", "#aaaaaa"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#aaaaaa"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#f0f0f0"),
            ("colors.tabs.selected.odd.bg", "#46464c"),
            ("colors.tabs.selected.even.fg", "#f0f0f0"),
            ("colors.tabs.selected.even.bg", "#46464c"),
            ("colors.tabs.pinned.odd.fg", "#aaaaaa"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#aaaaaa"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#f0f0f0"),
            ("colors.tabs.pinned.selected.odd.bg", "#46464c"),
            ("colors.tabs.pinned.selected.even.fg", "#f0f0f0"),
            ("colors.tabs.pinned.selected.even.bg", "#46464c"),
            ("colors.statusbar.normal.fg", "#8c8c8c"),
            ("colors.statusbar.normal.bg", "#1e1e21"),
            ("colors.statusbar.insert.fg", "#78c878"),
            ("colors.statusbar.insert.bg", "#1e1e21"),
            ("colors.statusbar.passthrough.fg", "#78a0e6"),
            ("colors.statusbar.passthrough.bg", "#1e1e21"),
            ("colors.statusbar.private.fg", "#c88ce6"),
            ("colors.statusbar.private.bg", "#1e1e21"),
            ("colors.statusbar.command.fg", "#ffffff"),
            ("colors.statusbar.command.bg", "#1e1e21"),
            ("colors.statusbar.command.private.fg", "#ffffff"),
            ("colors.statusbar.command.private.bg", "#1e1e21"),
            ("colors.statusbar.caret.fg", "#e6a078"),
            ("colors.statusbar.caret.bg", "#1e1e21"),
            ("colors.statusbar.caret.selection.fg", "#e678c8"),
            ("colors.statusbar.caret.selection.bg", "#1e1e21"),
            ("colors.statusbar.url.fg", "#8c8c8c"),
            ("colors.statusbar.url.success.http.fg", "#8c8c8c"),
            ("colors.statusbar.url.success.https.fg", "#8c8c8c"),
            (
                "colors.completion.fg",
                "[\"#ebebeb\", \"#aaaaaa\", \"#8caac8\"]",
            ),
            ("colors.completion.odd.bg", "#18181b"),
            ("colors.completion.even.bg", "#18181b"),
            ("colors.completion.category.fg", "#c8c878"),
            ("colors.completion.category.bg", "#2d2d34"),
            ("colors.completion.category.border.top", "#2d2d34"),
            ("colors.completion.category.border.bottom", "#2d2d34"),
            ("colors.completion.item.selected.fg", "#ebebeb"),
            ("colors.completion.item.selected.bg", "#465a82"),
            ("colors.completion.item.selected.border.top", "#465a82"),
            ("colors.completion.item.selected.border.bottom", "#465a82"),
            ("colors.messages.error.fg", "#ffb450"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#ffb450"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#ffb450"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#ffc878"),
            ("colors.prompts.bg", "#1e1e21"),
            ("colors.prompts.selected.fg", "#ebebeb"),
            ("colors.prompts.selected.bg", "#465a82"),
            ("colors.keyhint.fg", "#c8c8c8"),
            ("colors.keyhint.suffix.fg", "#e6be6e"),
            ("colors.keyhint.bg", "#18181b"),
            ("colors.hints.fg", "black"),
            (
                "colors.hints.bg",
                "qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8))",
            ),
            ("colors.hints.match.fg", "green"),
        ],
        extra: Extra {
            pane_focused: "#5a8cdc",
            pane_unfocused: "#46464e",
            discarded: "#6e6e6e",
            hover: "#24242a",
            caret_help: "#a0a0a0",
            prompt_hint: "#c8c8c8",
            gap: None,
        },
        page: None,
    },
    Theme {
        name: "light",
        label: "Light",
        about: "A light look in GitHub's colours",
        colors: &[
            ("colors.tabs.bar.bg", "#e8e8ec"),
            ("colors.tabs.odd.fg", "#57606a"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#57606a"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#1f2328"),
            ("colors.tabs.selected.odd.bg", "#ffffff"),
            ("colors.tabs.selected.even.fg", "#1f2328"),
            ("colors.tabs.selected.even.bg", "#ffffff"),
            ("colors.tabs.pinned.odd.fg", "#57606a"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#57606a"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#1f2328"),
            ("colors.tabs.pinned.selected.odd.bg", "#ffffff"),
            ("colors.tabs.pinned.selected.even.fg", "#1f2328"),
            ("colors.tabs.pinned.selected.even.bg", "#ffffff"),
            ("colors.statusbar.normal.fg", "#57606a"),
            ("colors.statusbar.normal.bg", "#e8e8ec"),
            ("colors.statusbar.insert.fg", "#1a7f37"),
            ("colors.statusbar.insert.bg", "#e8e8ec"),
            ("colors.statusbar.passthrough.fg", "#0969da"),
            ("colors.statusbar.passthrough.bg", "#e8e8ec"),
            ("colors.statusbar.private.fg", "#8250df"),
            ("colors.statusbar.private.bg", "#e8e8ec"),
            ("colors.statusbar.command.fg", "#1f2328"),
            ("colors.statusbar.command.bg", "#e8e8ec"),
            ("colors.statusbar.command.private.fg", "#1f2328"),
            ("colors.statusbar.command.private.bg", "#e8e8ec"),
            ("colors.statusbar.caret.fg", "#bc4c00"),
            ("colors.statusbar.caret.bg", "#e8e8ec"),
            ("colors.statusbar.caret.selection.fg", "#bf3989"),
            ("colors.statusbar.caret.selection.bg", "#e8e8ec"),
            ("colors.statusbar.url.fg", "#6e7781"),
            ("colors.statusbar.url.success.http.fg", "#424a53"),
            ("colors.statusbar.url.success.https.fg", "#424a53"),
            (
                "colors.completion.fg",
                "[\"#1f2328\", \"#57606a\", \"#0969da\"]",
            ),
            ("colors.completion.odd.bg", "#ffffff"),
            ("colors.completion.even.bg", "#ffffff"),
            ("colors.completion.category.fg", "#9a6700"),
            ("colors.completion.category.bg", "#eaeef2"),
            ("colors.completion.category.border.top", "#eaeef2"),
            ("colors.completion.category.border.bottom", "#eaeef2"),
            ("colors.completion.item.selected.fg", "#1f2328"),
            ("colors.completion.item.selected.bg", "#ddf4ff"),
            ("colors.completion.item.selected.border.top", "#ddf4ff"),
            ("colors.completion.item.selected.border.bottom", "#ddf4ff"),
            ("colors.messages.error.fg", "#cf222e"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#9a6700"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#bc4c00"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#9a6700"),
            ("colors.prompts.bg", "#e8e8ec"),
            ("colors.prompts.selected.fg", "#1f2328"),
            ("colors.prompts.selected.bg", "#ddf4ff"),
            ("colors.keyhint.fg", "#424a53"),
            ("colors.keyhint.suffix.fg", "#9a6700"),
            ("colors.keyhint.bg", "#ffffff"),
            ("colors.hints.fg", "#1f2328"),
            ("colors.hints.bg", "#fff8c5"),
            ("colors.hints.match.fg", "#8c959f"),
        ],
        extra: Extra {
            pane_focused: "#0969da",
            pane_unfocused: "#d0d7de",
            discarded: "#8c959f",
            hover: "#f3f4f6",
            caret_help: "#6e7781",
            prompt_hint: "#57606a",
            gap: Some("#d0d7de"),
        },
        page: Some(PageColors {
            bg: "#ffffff",
            fg: "#1f2328",
            muted: "#57606a",
            accent: "#0969da",
            panel: "#f6f8fa",
            border: "#d0d7de",
        }),
    },
    Theme {
        name: "catppuccin-mocha",
        label: "Catppuccin Mocha",
        about: "Catppuccin's darkest flavour",
        colors: &[
            ("colors.tabs.bar.bg", "#181825"),
            ("colors.tabs.odd.fg", "#a6adc8"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#a6adc8"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#cdd6f4"),
            ("colors.tabs.selected.odd.bg", "#313244"),
            ("colors.tabs.selected.even.fg", "#cdd6f4"),
            ("colors.tabs.selected.even.bg", "#313244"),
            ("colors.tabs.pinned.odd.fg", "#a6adc8"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#a6adc8"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#cdd6f4"),
            ("colors.tabs.pinned.selected.odd.bg", "#313244"),
            ("colors.tabs.pinned.selected.even.fg", "#cdd6f4"),
            ("colors.tabs.pinned.selected.even.bg", "#313244"),
            ("colors.statusbar.normal.fg", "#a6adc8"),
            ("colors.statusbar.normal.bg", "#181825"),
            ("colors.statusbar.insert.fg", "#a6e3a1"),
            ("colors.statusbar.insert.bg", "#181825"),
            ("colors.statusbar.passthrough.fg", "#89b4fa"),
            ("colors.statusbar.passthrough.bg", "#181825"),
            ("colors.statusbar.private.fg", "#cba6f7"),
            ("colors.statusbar.private.bg", "#181825"),
            ("colors.statusbar.command.fg", "#cdd6f4"),
            ("colors.statusbar.command.bg", "#181825"),
            ("colors.statusbar.command.private.fg", "#cdd6f4"),
            ("colors.statusbar.command.private.bg", "#181825"),
            ("colors.statusbar.caret.fg", "#fab387"),
            ("colors.statusbar.caret.bg", "#181825"),
            ("colors.statusbar.caret.selection.fg", "#f5c2e7"),
            ("colors.statusbar.caret.selection.bg", "#181825"),
            ("colors.statusbar.url.fg", "#9399b2"),
            ("colors.statusbar.url.success.http.fg", "#bac2de"),
            ("colors.statusbar.url.success.https.fg", "#bac2de"),
            (
                "colors.completion.fg",
                "[\"#cdd6f4\", \"#a6adc8\", \"#89b4fa\"]",
            ),
            ("colors.completion.odd.bg", "#1e1e2e"),
            ("colors.completion.even.bg", "#1e1e2e"),
            ("colors.completion.category.fg", "#cba6f7"),
            ("colors.completion.category.bg", "#313244"),
            ("colors.completion.category.border.top", "#313244"),
            ("colors.completion.category.border.bottom", "#313244"),
            ("colors.completion.item.selected.fg", "#cdd6f4"),
            ("colors.completion.item.selected.bg", "#45475a"),
            ("colors.completion.item.selected.border.top", "#45475a"),
            ("colors.completion.item.selected.border.bottom", "#45475a"),
            ("colors.messages.error.fg", "#f38ba8"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#f9e2af"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#fab387"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#f9e2af"),
            ("colors.prompts.bg", "#181825"),
            ("colors.prompts.selected.fg", "#cdd6f4"),
            ("colors.prompts.selected.bg", "#45475a"),
            ("colors.keyhint.fg", "#bac2de"),
            ("colors.keyhint.suffix.fg", "#f9e2af"),
            ("colors.keyhint.bg", "#1e1e2e"),
            ("colors.hints.fg", "#11111b"),
            ("colors.hints.bg", "#f9e2af"),
            ("colors.hints.match.fg", "#6c7086"),
        ],
        extra: Extra {
            pane_focused: "#89b4fa",
            pane_unfocused: "#45475a",
            discarded: "#6c7086",
            hover: "#313244",
            caret_help: "#7f849c",
            prompt_hint: "#a6adc8",
            gap: Some("#45475a"),
        },
        page: Some(PageColors {
            bg: "#1e1e2e",
            fg: "#cdd6f4",
            muted: "#a6adc8",
            accent: "#89b4fa",
            panel: "#181825",
            border: "#45475a",
        }),
    },
    Theme {
        name: "catppuccin-latte",
        label: "Catppuccin Latte",
        about: "Catppuccin's light flavour",
        colors: &[
            ("colors.tabs.bar.bg", "#e6e9ef"),
            ("colors.tabs.odd.fg", "#6c6f85"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#6c6f85"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#4c4f69"),
            ("colors.tabs.selected.odd.bg", "#ccd0da"),
            ("colors.tabs.selected.even.fg", "#4c4f69"),
            ("colors.tabs.selected.even.bg", "#ccd0da"),
            ("colors.tabs.pinned.odd.fg", "#6c6f85"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#6c6f85"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#4c4f69"),
            ("colors.tabs.pinned.selected.odd.bg", "#ccd0da"),
            ("colors.tabs.pinned.selected.even.fg", "#4c4f69"),
            ("colors.tabs.pinned.selected.even.bg", "#ccd0da"),
            ("colors.statusbar.normal.fg", "#6c6f85"),
            ("colors.statusbar.normal.bg", "#e6e9ef"),
            ("colors.statusbar.insert.fg", "#40a02b"),
            ("colors.statusbar.insert.bg", "#e6e9ef"),
            ("colors.statusbar.passthrough.fg", "#1e66f5"),
            ("colors.statusbar.passthrough.bg", "#e6e9ef"),
            ("colors.statusbar.private.fg", "#8839ef"),
            ("colors.statusbar.private.bg", "#e6e9ef"),
            ("colors.statusbar.command.fg", "#4c4f69"),
            ("colors.statusbar.command.bg", "#e6e9ef"),
            ("colors.statusbar.command.private.fg", "#4c4f69"),
            ("colors.statusbar.command.private.bg", "#e6e9ef"),
            ("colors.statusbar.caret.fg", "#fe640b"),
            ("colors.statusbar.caret.bg", "#e6e9ef"),
            ("colors.statusbar.caret.selection.fg", "#ea76cb"),
            ("colors.statusbar.caret.selection.bg", "#e6e9ef"),
            ("colors.statusbar.url.fg", "#7c7f93"),
            ("colors.statusbar.url.success.http.fg", "#5c5f77"),
            ("colors.statusbar.url.success.https.fg", "#5c5f77"),
            (
                "colors.completion.fg",
                "[\"#4c4f69\", \"#6c6f85\", \"#1e66f5\"]",
            ),
            ("colors.completion.odd.bg", "#eff1f5"),
            ("colors.completion.even.bg", "#eff1f5"),
            ("colors.completion.category.fg", "#8839ef"),
            ("colors.completion.category.bg", "#ccd0da"),
            ("colors.completion.category.border.top", "#ccd0da"),
            ("colors.completion.category.border.bottom", "#ccd0da"),
            ("colors.completion.item.selected.fg", "#4c4f69"),
            ("colors.completion.item.selected.bg", "#bcc0cc"),
            ("colors.completion.item.selected.border.top", "#bcc0cc"),
            ("colors.completion.item.selected.border.bottom", "#bcc0cc"),
            ("colors.messages.error.fg", "#d20f39"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#df8e1d"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#fe640b"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#df8e1d"),
            ("colors.prompts.bg", "#e6e9ef"),
            ("colors.prompts.selected.fg", "#4c4f69"),
            ("colors.prompts.selected.bg", "#bcc0cc"),
            ("colors.keyhint.fg", "#5c5f77"),
            ("colors.keyhint.suffix.fg", "#df8e1d"),
            ("colors.keyhint.bg", "#eff1f5"),
            ("colors.hints.fg", "#4c4f69"),
            ("colors.hints.bg", "#df8e1d"),
            ("colors.hints.match.fg", "#eff1f5"),
        ],
        extra: Extra {
            pane_focused: "#1e66f5",
            pane_unfocused: "#bcc0cc",
            discarded: "#9ca0b0",
            hover: "#dce0e8",
            caret_help: "#8c8fa1",
            prompt_hint: "#6c6f85",
            gap: Some("#bcc0cc"),
        },
        page: Some(PageColors {
            bg: "#eff1f5",
            fg: "#4c4f69",
            muted: "#6c6f85",
            accent: "#1e66f5",
            panel: "#e6e9ef",
            border: "#bcc0cc",
        }),
    },
    Theme {
        name: "gruvbox-dark",
        label: "Gruvbox Dark",
        about: "Gruvbox, dark with the hard background",
        colors: &[
            ("colors.tabs.bar.bg", "#1d2021"),
            ("colors.tabs.odd.fg", "#a89984"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#a89984"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#ebdbb2"),
            ("colors.tabs.selected.odd.bg", "#3c3836"),
            ("colors.tabs.selected.even.fg", "#ebdbb2"),
            ("colors.tabs.selected.even.bg", "#3c3836"),
            ("colors.tabs.pinned.odd.fg", "#a89984"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#a89984"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#ebdbb2"),
            ("colors.tabs.pinned.selected.odd.bg", "#3c3836"),
            ("colors.tabs.pinned.selected.even.fg", "#ebdbb2"),
            ("colors.tabs.pinned.selected.even.bg", "#3c3836"),
            ("colors.statusbar.normal.fg", "#a89984"),
            ("colors.statusbar.normal.bg", "#1d2021"),
            ("colors.statusbar.insert.fg", "#b8bb26"),
            ("colors.statusbar.insert.bg", "#1d2021"),
            ("colors.statusbar.passthrough.fg", "#83a598"),
            ("colors.statusbar.passthrough.bg", "#1d2021"),
            ("colors.statusbar.private.fg", "#d3869b"),
            ("colors.statusbar.private.bg", "#1d2021"),
            ("colors.statusbar.command.fg", "#ebdbb2"),
            ("colors.statusbar.command.bg", "#1d2021"),
            ("colors.statusbar.command.private.fg", "#ebdbb2"),
            ("colors.statusbar.command.private.bg", "#1d2021"),
            ("colors.statusbar.caret.fg", "#fe8019"),
            ("colors.statusbar.caret.bg", "#1d2021"),
            ("colors.statusbar.caret.selection.fg", "#8ec07c"),
            ("colors.statusbar.caret.selection.bg", "#1d2021"),
            ("colors.statusbar.url.fg", "#928374"),
            ("colors.statusbar.url.success.http.fg", "#d5c4a1"),
            ("colors.statusbar.url.success.https.fg", "#d5c4a1"),
            (
                "colors.completion.fg",
                "[\"#ebdbb2\", \"#a89984\", \"#83a598\"]",
            ),
            ("colors.completion.odd.bg", "#282828"),
            ("colors.completion.even.bg", "#282828"),
            ("colors.completion.category.fg", "#fabd2f"),
            ("colors.completion.category.bg", "#3c3836"),
            ("colors.completion.category.border.top", "#3c3836"),
            ("colors.completion.category.border.bottom", "#3c3836"),
            ("colors.completion.item.selected.fg", "#fbf1c7"),
            ("colors.completion.item.selected.bg", "#504945"),
            ("colors.completion.item.selected.border.top", "#504945"),
            ("colors.completion.item.selected.border.bottom", "#504945"),
            ("colors.messages.error.fg", "#fb4934"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#fabd2f"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#fe8019"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#fabd2f"),
            ("colors.prompts.bg", "#1d2021"),
            ("colors.prompts.selected.fg", "#fbf1c7"),
            ("colors.prompts.selected.bg", "#504945"),
            ("colors.keyhint.fg", "#d5c4a1"),
            ("colors.keyhint.suffix.fg", "#fabd2f"),
            ("colors.keyhint.bg", "#282828"),
            ("colors.hints.fg", "#1d2021"),
            ("colors.hints.bg", "#fabd2f"),
            ("colors.hints.match.fg", "#7c6f64"),
        ],
        extra: Extra {
            pane_focused: "#83a598",
            pane_unfocused: "#504945",
            discarded: "#7c6f64",
            hover: "#32302f",
            caret_help: "#928374",
            prompt_hint: "#bdae93",
            gap: Some("#504945"),
        },
        page: Some(PageColors {
            bg: "#282828",
            fg: "#ebdbb2",
            muted: "#a89984",
            accent: "#83a598",
            panel: "#32302f",
            border: "#504945",
        }),
    },
    Theme {
        name: "gruvbox-light",
        label: "Gruvbox Light",
        about: "Gruvbox, light",
        colors: &[
            ("colors.tabs.bar.bg", "#ebdbb2"),
            ("colors.tabs.odd.fg", "#665c54"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#665c54"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#282828"),
            ("colors.tabs.selected.odd.bg", "#fbf1c7"),
            ("colors.tabs.selected.even.fg", "#282828"),
            ("colors.tabs.selected.even.bg", "#fbf1c7"),
            ("colors.tabs.pinned.odd.fg", "#665c54"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#665c54"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#282828"),
            ("colors.tabs.pinned.selected.odd.bg", "#fbf1c7"),
            ("colors.tabs.pinned.selected.even.fg", "#282828"),
            ("colors.tabs.pinned.selected.even.bg", "#fbf1c7"),
            ("colors.statusbar.normal.fg", "#665c54"),
            ("colors.statusbar.normal.bg", "#ebdbb2"),
            ("colors.statusbar.insert.fg", "#79740e"),
            ("colors.statusbar.insert.bg", "#ebdbb2"),
            ("colors.statusbar.passthrough.fg", "#076678"),
            ("colors.statusbar.passthrough.bg", "#ebdbb2"),
            ("colors.statusbar.private.fg", "#8f3f71"),
            ("colors.statusbar.private.bg", "#ebdbb2"),
            ("colors.statusbar.command.fg", "#282828"),
            ("colors.statusbar.command.bg", "#ebdbb2"),
            ("colors.statusbar.command.private.fg", "#282828"),
            ("colors.statusbar.command.private.bg", "#ebdbb2"),
            ("colors.statusbar.caret.fg", "#af3a03"),
            ("colors.statusbar.caret.bg", "#ebdbb2"),
            ("colors.statusbar.caret.selection.fg", "#427b58"),
            ("colors.statusbar.caret.selection.bg", "#ebdbb2"),
            ("colors.statusbar.url.fg", "#7c6f64"),
            ("colors.statusbar.url.success.http.fg", "#504945"),
            ("colors.statusbar.url.success.https.fg", "#504945"),
            (
                "colors.completion.fg",
                "[\"#3c3836\", \"#7c6f64\", \"#076678\"]",
            ),
            ("colors.completion.odd.bg", "#fbf1c7"),
            ("colors.completion.even.bg", "#fbf1c7"),
            ("colors.completion.category.fg", "#b57614"),
            ("colors.completion.category.bg", "#ebdbb2"),
            ("colors.completion.category.border.top", "#ebdbb2"),
            ("colors.completion.category.border.bottom", "#ebdbb2"),
            ("colors.completion.item.selected.fg", "#282828"),
            ("colors.completion.item.selected.bg", "#d5c4a1"),
            ("colors.completion.item.selected.border.top", "#d5c4a1"),
            ("colors.completion.item.selected.border.bottom", "#d5c4a1"),
            ("colors.messages.error.fg", "#9d0006"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#b57614"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#af3a03"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#b57614"),
            ("colors.prompts.bg", "#ebdbb2"),
            ("colors.prompts.selected.fg", "#282828"),
            ("colors.prompts.selected.bg", "#d5c4a1"),
            ("colors.keyhint.fg", "#504945"),
            ("colors.keyhint.suffix.fg", "#b57614"),
            ("colors.keyhint.bg", "#fbf1c7"),
            ("colors.hints.fg", "#282828"),
            ("colors.hints.bg", "#fabd2f"),
            ("colors.hints.match.fg", "#7c6f64"),
        ],
        extra: Extra {
            pane_focused: "#076678",
            pane_unfocused: "#bdae93",
            discarded: "#a89984",
            hover: "#f2e5bc",
            caret_help: "#7c6f64",
            prompt_hint: "#665c54",
            gap: Some("#bdae93"),
        },
        page: Some(PageColors {
            bg: "#fbf1c7",
            fg: "#3c3836",
            muted: "#7c6f64",
            accent: "#076678",
            panel: "#f2e5bc",
            border: "#d5c4a1",
        }),
    },
    Theme {
        name: "nord",
        label: "Nord",
        about: "Nord's polar night and frost",
        colors: &[
            ("colors.tabs.bar.bg", "#2e3440"),
            ("colors.tabs.odd.fg", "#d8dee9"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#d8dee9"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#eceff4"),
            ("colors.tabs.selected.odd.bg", "#4c566a"),
            ("colors.tabs.selected.even.fg", "#eceff4"),
            ("colors.tabs.selected.even.bg", "#4c566a"),
            ("colors.tabs.pinned.odd.fg", "#d8dee9"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#d8dee9"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#eceff4"),
            ("colors.tabs.pinned.selected.odd.bg", "#4c566a"),
            ("colors.tabs.pinned.selected.even.fg", "#eceff4"),
            ("colors.tabs.pinned.selected.even.bg", "#4c566a"),
            ("colors.statusbar.normal.fg", "#d8dee9"),
            ("colors.statusbar.normal.bg", "#2e3440"),
            ("colors.statusbar.insert.fg", "#a3be8c"),
            ("colors.statusbar.insert.bg", "#2e3440"),
            ("colors.statusbar.passthrough.fg", "#88c0d0"),
            ("colors.statusbar.passthrough.bg", "#2e3440"),
            ("colors.statusbar.private.fg", "#b48ead"),
            ("colors.statusbar.private.bg", "#2e3440"),
            ("colors.statusbar.command.fg", "#eceff4"),
            ("colors.statusbar.command.bg", "#2e3440"),
            ("colors.statusbar.command.private.fg", "#eceff4"),
            ("colors.statusbar.command.private.bg", "#2e3440"),
            ("colors.statusbar.caret.fg", "#d08770"),
            ("colors.statusbar.caret.bg", "#2e3440"),
            ("colors.statusbar.caret.selection.fg", "#bf616a"),
            ("colors.statusbar.caret.selection.bg", "#2e3440"),
            ("colors.statusbar.url.fg", "#81a1c1"),
            ("colors.statusbar.url.success.http.fg", "#e5e9f0"),
            ("colors.statusbar.url.success.https.fg", "#e5e9f0"),
            (
                "colors.completion.fg",
                "[\"#eceff4\", \"#d8dee9\", \"#88c0d0\"]",
            ),
            ("colors.completion.odd.bg", "#3b4252"),
            ("colors.completion.even.bg", "#3b4252"),
            ("colors.completion.category.fg", "#ebcb8b"),
            ("colors.completion.category.bg", "#434c5e"),
            ("colors.completion.category.border.top", "#434c5e"),
            ("colors.completion.category.border.bottom", "#434c5e"),
            ("colors.completion.item.selected.fg", "#eceff4"),
            ("colors.completion.item.selected.bg", "#4c566a"),
            ("colors.completion.item.selected.border.top", "#4c566a"),
            ("colors.completion.item.selected.border.bottom", "#4c566a"),
            ("colors.messages.error.fg", "#bf616a"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#ebcb8b"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#d08770"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#ebcb8b"),
            ("colors.prompts.bg", "#2e3440"),
            ("colors.prompts.selected.fg", "#eceff4"),
            ("colors.prompts.selected.bg", "#4c566a"),
            ("colors.keyhint.fg", "#d8dee9"),
            ("colors.keyhint.suffix.fg", "#ebcb8b"),
            ("colors.keyhint.bg", "#3b4252"),
            ("colors.hints.fg", "#2e3440"),
            ("colors.hints.bg", "#ebcb8b"),
            ("colors.hints.match.fg", "#5e81ac"),
        ],
        extra: Extra {
            pane_focused: "#88c0d0",
            pane_unfocused: "#434c5e",
            discarded: "#616e88",
            hover: "#434c5e",
            caret_help: "#81a1c1",
            prompt_hint: "#d8dee9",
            gap: Some("#434c5e"),
        },
        page: Some(PageColors {
            bg: "#2e3440",
            fg: "#d8dee9",
            muted: "#81a1c1",
            accent: "#88c0d0",
            panel: "#3b4252",
            border: "#4c566a",
        }),
    },
    Theme {
        name: "tokyo-night",
        label: "Tokyo Night",
        about: "Tokyo Night, the night style",
        colors: &[
            ("colors.tabs.bar.bg", "#16161e"),
            ("colors.tabs.odd.fg", "#737aa2"),
            ("colors.tabs.odd.bg", "transparent"),
            ("colors.tabs.even.fg", "#737aa2"),
            ("colors.tabs.even.bg", "transparent"),
            ("colors.tabs.selected.odd.fg", "#c0caf5"),
            ("colors.tabs.selected.odd.bg", "#292e42"),
            ("colors.tabs.selected.even.fg", "#c0caf5"),
            ("colors.tabs.selected.even.bg", "#292e42"),
            ("colors.tabs.pinned.odd.fg", "#737aa2"),
            ("colors.tabs.pinned.odd.bg", "transparent"),
            ("colors.tabs.pinned.even.fg", "#737aa2"),
            ("colors.tabs.pinned.even.bg", "transparent"),
            ("colors.tabs.pinned.selected.odd.fg", "#c0caf5"),
            ("colors.tabs.pinned.selected.odd.bg", "#292e42"),
            ("colors.tabs.pinned.selected.even.fg", "#c0caf5"),
            ("colors.tabs.pinned.selected.even.bg", "#292e42"),
            ("colors.statusbar.normal.fg", "#a9b1d6"),
            ("colors.statusbar.normal.bg", "#16161e"),
            ("colors.statusbar.insert.fg", "#9ece6a"),
            ("colors.statusbar.insert.bg", "#16161e"),
            ("colors.statusbar.passthrough.fg", "#7aa2f7"),
            ("colors.statusbar.passthrough.bg", "#16161e"),
            ("colors.statusbar.private.fg", "#bb9af7"),
            ("colors.statusbar.private.bg", "#16161e"),
            ("colors.statusbar.command.fg", "#c0caf5"),
            ("colors.statusbar.command.bg", "#16161e"),
            ("colors.statusbar.command.private.fg", "#c0caf5"),
            ("colors.statusbar.command.private.bg", "#16161e"),
            ("colors.statusbar.caret.fg", "#ff9e64"),
            ("colors.statusbar.caret.bg", "#16161e"),
            ("colors.statusbar.caret.selection.fg", "#f7768e"),
            ("colors.statusbar.caret.selection.bg", "#16161e"),
            ("colors.statusbar.url.fg", "#737aa2"),
            ("colors.statusbar.url.success.http.fg", "#a9b1d6"),
            ("colors.statusbar.url.success.https.fg", "#a9b1d6"),
            (
                "colors.completion.fg",
                "[\"#c0caf5\", \"#a9b1d6\", \"#7aa2f7\"]",
            ),
            ("colors.completion.odd.bg", "#1a1b26"),
            ("colors.completion.even.bg", "#1a1b26"),
            ("colors.completion.category.fg", "#bb9af7"),
            ("colors.completion.category.bg", "#292e42"),
            ("colors.completion.category.border.top", "#292e42"),
            ("colors.completion.category.border.bottom", "#292e42"),
            ("colors.completion.item.selected.fg", "#c0caf5"),
            ("colors.completion.item.selected.bg", "#394b70"),
            ("colors.completion.item.selected.border.top", "#394b70"),
            ("colors.completion.item.selected.border.bottom", "#394b70"),
            ("colors.messages.error.fg", "#f7768e"),
            ("colors.messages.error.bg", "transparent"),
            ("colors.messages.error.border", "transparent"),
            ("colors.messages.warning.fg", "#e0af68"),
            ("colors.messages.warning.bg", "transparent"),
            ("colors.messages.warning.border", "transparent"),
            ("colors.messages.info.fg", "#ff9e64"),
            ("colors.messages.info.bg", "transparent"),
            ("colors.messages.info.border", "transparent"),
            ("colors.prompts.fg", "#e0af68"),
            ("colors.prompts.bg", "#16161e"),
            ("colors.prompts.selected.fg", "#c0caf5"),
            ("colors.prompts.selected.bg", "#394b70"),
            ("colors.keyhint.fg", "#a9b1d6"),
            ("colors.keyhint.suffix.fg", "#e0af68"),
            ("colors.keyhint.bg", "#1a1b26"),
            ("colors.hints.fg", "#16161e"),
            ("colors.hints.bg", "#e0af68"),
            ("colors.hints.match.fg", "#565f89"),
        ],
        extra: Extra {
            pane_focused: "#7aa2f7",
            pane_unfocused: "#292e42",
            discarded: "#565f89",
            hover: "#24283b",
            caret_help: "#565f89",
            prompt_hint: "#a9b1d6",
            gap: Some("#292e42"),
        },
        page: Some(PageColors {
            bg: "#1a1b26",
            fg: "#c0caf5",
            muted: "#a9b1d6",
            accent: "#7aa2f7",
            panel: "#16161e",
            border: "#292e42",
        }),
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Scope;
    use std::collections::HashSet;

    #[test]
    fn every_theme_sets_every_chrome_key_once() {
        let want: HashSet<&str> = CHROME_KEYS.iter().copied().collect();
        assert_eq!(want.len(), CHROME_KEYS.len(), "CHROME_KEYS has a duplicate");
        let mut names = HashSet::new();
        for t in THEMES {
            assert!(names.insert(t.name), "{} twice", t.name);
            let keys: Vec<&str> = t.colors.iter().map(|(k, _)| *k).collect();
            let set: HashSet<&str> = keys.iter().copied().collect();
            assert_eq!(set.len(), keys.len(), "{}: a key twice", t.name);
            assert_eq!(set, want, "{}: not exactly the chrome keys", t.name);
        }
        assert_eq!(THEMES[0].name, DEFAULT);
    }

    #[test]
    fn every_key_is_a_colour_setting() {
        for k in CHROME_KEYS {
            assert!(k.starts_with("colors."), "{k}");
            assert!(config::spec(k).is_some(), "{k} is no setting");
        }
    }

    #[test]
    fn every_value_parses() {
        for t in THEMES {
            for (k, v) in t.colors {
                let spec = config::spec(k).unwrap();
                let parsed = config::parse_value(spec, v)
                    .unwrap_or_else(|e| panic!("{}: {k} = {v}: {e}", t.name));
                let colors = value_colors(&parsed)
                    .unwrap_or_else(|| panic!("{}: {k} = {v} is no colour", t.name));
                if *k == "colors.completion.fg" {
                    assert_eq!(colors.len(), 3, "{}: one colour per column", t.name);
                }
            }
            let x = &t.extra;
            for v in [
                x.pane_focused,
                x.pane_unfocused,
                x.discarded,
                x.hover,
                x.caret_help,
                x.prompt_hint,
            ]
            .into_iter()
            .chain(x.gap)
            {
                assert!(parse_color(v).is_some(), "{}: {v}", t.name);
            }
            if let Some(p) = &t.page {
                for v in [p.bg, p.fg, p.muted, p.accent, p.panel, p.border] {
                    assert!(parse_color(v).is_some(), "{}: {v}", t.name);
                }
            }
        }
    }

    #[test]
    fn colors_theme_offers_the_themes() {
        let spec = config::spec("colors.theme").expect("colors.theme");
        assert_eq!(spec.valid, names().collect::<Vec<_>>().as_slice());
        assert_eq!(
            Config::new().get("colors.theme"),
            Value::Str(DEFAULT.into())
        );
        assert!(!spec.desc.to_lowercase().contains("qutebrowser"));
    }

    /// `ermine` is the look `ui.rs` hard-coded before themes, colour for colour.
    #[test]
    fn ermine_is_the_look_before_themes() {
        let c = Config::new();
        let rgb = |k: &str| {
            let [r, g, b, a] = color(&c, k);
            assert_eq!(a, 255, "{k} is opaque");
            [r, g, b]
        };
        let bar = [30, 30, 33];
        for (k, want) in [
            ("colors.tabs.bar.bg", bar),
            ("colors.tabs.odd.fg", [170, 170, 170]),
            ("colors.tabs.even.fg", [170, 170, 170]),
            ("colors.tabs.selected.odd.fg", [240, 240, 240]),
            ("colors.tabs.selected.odd.bg", [70, 70, 76]),
            ("colors.tabs.selected.even.bg", [70, 70, 76]),
            ("colors.tabs.pinned.odd.fg", [170, 170, 170]),
            ("colors.tabs.pinned.selected.even.bg", [70, 70, 76]),
            ("colors.statusbar.normal.bg", bar),
            ("colors.statusbar.insert.bg", bar),
            ("colors.statusbar.command.bg", bar),
            ("colors.statusbar.private.bg", bar),
            // egui's default text colour, which the URL and the counters had.
            ("colors.statusbar.normal.fg", [140, 140, 140]),
            ("colors.statusbar.url.fg", [140, 140, 140]),
            ("colors.statusbar.url.success.https.fg", [140, 140, 140]),
            ("colors.statusbar.insert.fg", [120, 200, 120]),
            ("colors.statusbar.passthrough.fg", [120, 160, 230]),
            ("colors.statusbar.caret.fg", [230, 160, 120]),
            ("colors.statusbar.caret.selection.fg", [230, 120, 200]),
            ("colors.statusbar.private.fg", [200, 140, 230]),
            ("colors.statusbar.command.fg", [255, 255, 255]),
            ("colors.completion.even.bg", [24, 24, 27]),
            ("colors.completion.odd.bg", [24, 24, 27]),
            ("colors.completion.category.bg", [45, 45, 52]),
            ("colors.completion.category.fg", [200, 200, 120]),
            ("colors.completion.item.selected.bg", [70, 90, 130]),
            ("colors.completion.item.selected.fg", [235, 235, 235]),
            ("colors.messages.error.fg", [255, 180, 80]),
            ("colors.messages.info.fg", [255, 180, 80]),
            ("colors.prompts.fg", [255, 200, 120]),
            ("colors.prompts.bg", bar),
            ("colors.prompts.selected.bg", [70, 90, 130]),
            ("colors.keyhint.bg", [24, 24, 27]),
            ("colors.keyhint.fg", [200, 200, 200]),
            ("colors.keyhint.suffix.fg", [230, 190, 110]),
        ] {
            assert_eq!(rgb(k), want, "{k}");
        }
        assert_eq!(
            colors(&c, "colors.completion.fg"),
            vec![
                [235, 235, 235, 255],
                [170, 170, 170, 255],
                [140, 170, 200, 255]
            ]
        );
        // Unselected tabs and messages had no background.
        assert_eq!(color(&c, "colors.tabs.odd.bg")[3], 0);
        assert_eq!(color(&c, "colors.messages.warning.bg")[3], 0);
        // The hint labels keep qutebrowser's defaults.
        for k in [
            "colors.hints.fg",
            "colors.hints.bg",
            "colors.hints.match.fg",
        ] {
            assert_eq!(
                resolve(&c, k),
                crate::settings::default_value(k).unwrap(),
                "{k}"
            );
        }
        let x = &THEMES[0].extra;
        let p = |s: &str| parse_color(s).unwrap();
        assert_eq!(p(x.pane_focused), [90, 140, 220, 255]);
        assert_eq!(p(x.pane_unfocused), [70, 70, 78, 255]);
        assert_eq!(p(x.discarded), [110, 110, 110, 255]);
        assert_eq!(p(x.hover), [36, 36, 42, 255]);
        assert_eq!(p(x.caret_help), [160, 160, 160, 255]);
        assert_eq!(p(x.prompt_hint), [200, 200, 200, 255]);
        assert_eq!(x.gap, None);
        assert_eq!(page_css(&c), None);
    }

    #[test]
    fn the_user_beats_the_theme_beats_the_default() {
        let mut c = Config::new();
        let bar = "colors.tabs.bar.bg";
        c.set_str("colors.theme", "gruvbox-dark", None, Scope::Auto)
            .unwrap();
        assert_eq!(active(&c).name, "gruvbox-dark");
        assert_eq!(color(&c, bar), [0x1d, 0x20, 0x21, 255]);
        assert!(
            page_css(&c)
                .unwrap()
                .starts_with(":root{color-scheme:dark;--bg:#282828;")
        );
        // config.toml beats the theme, `:set` beats config.toml, `:set -t` beats both.
        c.set_str(bar, "#102030", None, Scope::File).unwrap();
        assert_eq!(color(&c, bar), [0x10, 0x20, 0x30, 255]);
        c.set_str(bar, "#405060", None, Scope::Auto).unwrap();
        assert_eq!(color(&c, bar), [0x40, 0x50, 0x60, 255]);
        c.set_str(bar, "red", None, Scope::Temp).unwrap();
        assert_eq!(color(&c, bar), [255, 0, 0, 255]);
        assert_eq!(resolve(&c, bar), Value::Str("red".into()));
        c.unset(bar, None, Scope::Auto);
        assert_eq!(color(&c, bar), [0x10, 0x20, 0x30, 255]);
        // A value the chrome cannot draw gives way to the theme.
        let mut c = Config::new();
        c.set_str("colors.theme", "gruvbox-dark", None, Scope::Temp)
            .unwrap();
        c.set_str(bar, "hsv(10, 20, 30)", None, Scope::Temp)
            .unwrap();
        assert_eq!(color(&c, bar), [0x1d, 0x20, 0x21, 255]);
        // One colour for every completion column.
        c.set_str("colors.completion.fg", "#010203", None, Scope::Temp)
            .unwrap();
        assert_eq!(colors(&c, "colors.completion.fg"), vec![[1, 2, 3, 255]]);
        // A key no theme sets: the default.
        assert_eq!(
            color(&c, "colors.statusbar.progress.bg"),
            [255, 255, 255, 255]
        );
        assert_eq!(
            resolve_str(&c, "colors.hints.bg"),
            "#fabd2f",
            "hints take the theme's label colours"
        );
    }

    #[test]
    fn colour_strings() {
        assert_eq!(parse_color("#abc"), Some([0xaa, 0xbb, 0xcc, 255]));
        assert_eq!(parse_color(" #A0B1C2 "), Some([0xa0, 0xb1, 0xc2, 255]));
        assert_eq!(parse_color("#80ff0000"), Some([255, 0, 0, 0x80]));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#ggg"), None);
        assert_eq!(parse_color("rgb(1, 2, 3)"), Some([1, 2, 3, 255]));
        assert_eq!(parse_color("rgba(0, 0, 0, 80%)"), Some([0, 0, 0, 204]));
        assert_eq!(
            parse_color("rgba(10, 20, 30, 0.5)"),
            Some([10, 20, 30, 128])
        );
        assert_eq!(parse_color("RGB(100%, 0%, 50%)"), Some([255, 0, 128, 255]));
        assert_eq!(parse_color("rgb(300, 0, 0)"), None);
        assert_eq!(parse_color("DarkGreen"), Some([0, 100, 0, 255]));
        assert_eq!(parse_color("transparent"), Some([0, 0, 0, 0]));
        assert_eq!(parse_color("hsv(1, 2, 3)"), None);
        assert_eq!(parse_color("nonsense"), None);
        assert_eq!(
            parse_color("qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #888888, stop:1 #505050)"),
            Some([0x88, 0x88, 0x88, 255])
        );
        assert_eq!(
            parse_color(
                "qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), \
                 stop:1 rgba(255, 197, 66, 0.8))"
            ),
            Some([255, 247, 133, 204])
        );
        assert_eq!(css([1, 2, 3, 255]), "#010203");
        assert!(is_light([255, 255, 255, 255]) && !is_light([30, 30, 33, 255]));
    }

    /// Light themes say so by their statusbar, which decides the chrome's own widgets.
    #[test]
    fn light_themes_are_light() {
        for t in THEMES {
            let bg = t.color("colors.statusbar.normal.bg").unwrap();
            let light = t.name.contains("light") || t.name.contains("latte");
            assert_eq!(is_light(bg), light, "{}", t.name);
        }
    }
}
