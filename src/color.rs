//! Parse the CSS-ish color strings the Settings panel accepts
//! (`#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)`, `rgba(...)`, a few names)
//! into egui colors. Kept permissive: the config file is hand-editable.

use egui::Color32;

pub fn parse(s: &str) -> Option<Color32> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "transparent" => return Some(Color32::TRANSPARENT),
        "white" => return Some(Color32::WHITE),
        "black" => return Some(Color32::BLACK),
        "red" => return Some(Color32::RED),
        "green" => return Some(Color32::GREEN),
        "blue" => return Some(Color32::BLUE),
        "gray" | "grey" => return Some(Color32::GRAY),
        _ => {}
    }
    if let Some(hex) = lower.strip_prefix('#') {
        return parse_hex(hex);
    }
    for prefix in ["rgba(", "rgb("] {
        if let Some(inner) = lower.strip_prefix(prefix) {
            let inner = inner.strip_suffix(')')?;
            return parse_rgb_list(inner);
        }
    }
    None
}

fn parse_hex(hex: &str) -> Option<Color32> {
    let v = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let short = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|n| n * 17);
    match hex.len() {
        3 => Some(Color32::from_rgb(short(0)?, short(1)?, short(2)?)),
        4 => Some(Color32::from_rgba_unmultiplied(
            short(0)?,
            short(1)?,
            short(2)?,
            short(3)?,
        )),
        6 => Some(Color32::from_rgb(v(0)?, v(2)?, v(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(v(0)?, v(2)?, v(4)?, v(6)?)),
        _ => None,
    }
}

fn parse_rgb_list(inner: &str) -> Option<Color32> {
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let chan = |p: &str| -> Option<u8> {
        if let Some(pct) = p.strip_suffix('%') {
            let f: f32 = pct.parse().ok()?;
            Some((f.clamp(0.0, 100.0) / 100.0 * 255.0).round() as u8)
        } else {
            let f: f32 = p.parse().ok()?;
            Some(f.clamp(0.0, 255.0).round() as u8)
        }
    };
    let (r, g, b) = (chan(parts[0])?, chan(parts[1])?, chan(parts[2])?);
    let a = if parts.len() == 4 {
        let f: f32 = parts[3].parse().ok()?;
        (f.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        255
    };
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

/// Perceived brightness in 0..=1, for picking a light or dark base theme
/// to go with a custom background.
pub fn luminance(c: Color32) -> f32 {
    let [r, g, b, _] = c.to_array();
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_forms() {
        assert_eq!(parse("#fff"), Some(Color32::from_rgb(255, 255, 255)));
        assert_eq!(parse("#1e1e1e"), Some(Color32::from_rgb(0x1e, 0x1e, 0x1e)));
        assert_eq!(
            parse("#1e1e1e80"),
            Some(Color32::from_rgba_unmultiplied(0x1e, 0x1e, 0x1e, 0x80))
        );
        assert_eq!(parse("#12345"), None);
    }

    #[test]
    fn rgb_forms() {
        assert_eq!(
            parse("rgba(28, 28, 30, 0.85)"),
            Some(Color32::from_rgba_unmultiplied(28, 28, 30, 217))
        );
        assert_eq!(parse("rgb(0,0,0)"), Some(Color32::from_rgb(0, 0, 0)));
        assert_eq!(parse("rgb(1,2)"), None);
    }

    #[test]
    fn names_and_garbage() {
        assert_eq!(parse("transparent"), Some(Color32::TRANSPARENT));
        assert_eq!(parse(" White "), Some(Color32::WHITE));
        assert_eq!(parse("nope"), None);
    }

    #[test]
    fn luminance_extremes() {
        assert!(luminance(Color32::BLACK) < 0.01);
        assert!(luminance(Color32::WHITE) > 0.99);
    }
}
