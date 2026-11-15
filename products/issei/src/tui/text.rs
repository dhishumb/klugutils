//! Terminal-width-aware string helpers.
//!
//! All widths are display columns (`unicode-width`), not bytes or chars:
//! a CJK character or most emoji take two columns, combining marks none.

use std::time::Duration;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const ELLIPSIS: char = '…';

/// Display width of `s` in terminal columns.
pub fn width(s: &str) -> usize {
    s.width()
}

fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// `s` cut to at most `max` columns, ending in `…` when anything was
/// cut. Never pads.
pub fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = char_width(c);
        if used + w > max - 1 {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push(ELLIPSIS);
    out
}

/// `s` truncated (with `…`) or right-padded with spaces to exactly
/// `width` columns — for aligned columns.
pub fn fit(s: &str, width_cols: usize) -> String {
    let mut out = truncate(s, width_cols);
    let w = width(&out);
    out.extend(std::iter::repeat_n(' ', width_cols.saturating_sub(w)));
    out
}

/// `s` cut to at most `max` columns by replacing its middle with `…`,
/// keeping both ends (paths, session ids). Never pads.
pub fn truncate_middle(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    match max {
        0 => return String::new(),
        1 => return ELLIPSIS.to_string(),
        _ => {}
    }
    let keep = max - 1;
    let head_max = keep.div_ceil(2);
    let tail_max = keep / 2;

    let mut head = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = char_width(c);
        if used + w > head_max {
            break;
        }
        used += w;
        head.push(c);
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let w = char_width(c);
        if used + w > tail_max {
            break;
        }
        used += w;
        tail.push(c);
    }
    head.push(ELLIPSIS);
    head.extend(tail.into_iter().rev());
    head
}

/// Compact duration: `850ms`, `12.3s`, `3m05s`, `1h02m`.
pub fn human_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let secs = d.as_secs();
    if secs < 60 {
        return format!("{:.1}s", d.as_secs_f64());
    }
    if secs < 3600 {
        return format!("{}m{:02}s", secs / 60, secs % 60);
    }
    format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
}

/// Binary-unit byte count: `512 B`, `1.5 KiB`, `3.2 MiB`.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    format!("{v:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_and_fit_count_columns() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
        assert_eq!(truncate("hello", 0), "");
        // Each CJK char is two columns: 4 columns hold one char + "…".
        assert_eq!(truncate("日本語です", 4), "日…");
        assert_eq!(width(&truncate("日本語です", 4)), 3);
        assert_eq!(fit("日本語です", 4), "日… ");
        assert_eq!(fit("ab", 4), "ab  ");
        assert_eq!(width(&fit("日本語です", 5)), 5);
    }

    #[test]
    fn truncate_middle_keeps_both_ends() {
        assert_eq!(truncate_middle("abcdefghij", 7), "abc…hij");
        assert_eq!(truncate_middle("abcdefghij", 6), "abc…ij");
        assert_eq!(truncate_middle("abc", 3), "abc");
        assert_eq!(truncate_middle("abc", 1), "…");
        assert_eq!(truncate_middle("abc", 0), "");
        let s = truncate_middle("日本語のテキスト", 7);
        assert!(width(&s) <= 7, "{s}");
        assert!(s.starts_with('日') && s.ends_with('ト'), "{s}");
    }

    #[test]
    fn human_units() {
        assert_eq!(human_duration(Duration::from_millis(850)), "850ms");
        assert_eq!(human_duration(Duration::from_millis(12_340)), "12.3s");
        assert_eq!(human_duration(Duration::from_secs(185)), "3m05s");
        assert_eq!(human_duration(Duration::from_secs(3720)), "1h02m");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 + 200 * 1024), "3.2 MiB");
        assert_eq!(human_bytes(1 << 30), "1.0 GiB");
    }
}
