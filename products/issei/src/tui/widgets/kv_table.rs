//! Two aligned columns: key, value (device info, session stats, help).

use std::borrow::Cow;

use ratatui::{buffer::Buffer, layout::Rect, style::Style, widgets::Widget};

use crate::tui::{text, theme::Theme};

/// Keys in the accent colour padded to a common width (left- or
/// right-aligned), then the value, each cut to fit. The key column never
/// takes more than half the width.
pub struct KvTable<'a> {
    rows: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    theme: Theme,
    keys_right: bool,
    gap: usize,
}

impl<'a> KvTable<'a> {
    pub fn new(theme: Theme) -> Self {
        Self {
            rows: Vec::new(),
            theme,
            keys_right: false,
            gap: 2,
        }
    }

    pub fn row(mut self, key: impl Into<Cow<'a, str>>, value: impl Into<Cow<'a, str>>) -> Self {
        self.rows.push((key.into(), value.into()));
        self
    }

    pub fn rows<K, V>(mut self, rows: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<Cow<'a, str>>,
        V: Into<Cow<'a, str>>,
    {
        self.rows
            .extend(rows.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// Right-align the keys against the value column.
    pub fn keys_right(mut self, right: bool) -> Self {
        self.keys_right = right;
        self
    }

    /// Widest key, in columns.
    pub fn key_width(&self) -> usize {
        self.rows
            .iter()
            .map(|(k, _)| text::width(k))
            .max()
            .unwrap_or(0)
    }

    /// Widest value, in columns.
    pub fn value_width(&self) -> usize {
        self.rows
            .iter()
            .map(|(_, v)| text::width(v))
            .max()
            .unwrap_or(0)
    }

    /// Columns needed to show every row uncut.
    pub fn natural_width(&self) -> usize {
        self.key_width() + self.gap + self.value_width()
    }
}

impl Widget for KvTable<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let w = area.width as usize;
        let key_w = self.key_width().min(w / 2);
        let val_x = area.x + (key_w + self.gap).min(w) as u16;
        let val_w = w.saturating_sub(key_w + self.gap);
        let key_style = Style::default().fg(self.theme.accent);
        let val_style = Style::default().fg(self.theme.fg);
        for (i, (k, v)) in self.rows.iter().take(area.height as usize).enumerate() {
            let y = area.y + i as u16;
            let key = text::truncate(k, key_w);
            let pad = if self.keys_right {
                key_w - text::width(&key)
            } else {
                0
            };
            buf.set_stringn(area.x + pad as u16, y, &key, key_w, key_style);
            if val_w > 0 {
                buf.set_stringn(val_x, y, text::truncate(v, val_w), val_w, val_style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn aligns_keys_and_cuts_values() {
        let t = KvTable::new(Theme::default())
            .row("device", "MacBook Pro Microphone")
            .row("rate", "48 kHz");
        assert_eq!(t.key_width(), 6);
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 2));
        t.render(buf.area, &mut buf);
        let r = rows(&buf);
        assert_eq!(r[0], "device  MacBook Pro…");
        assert_eq!(r[1], "rate    48 kHz      ");
        assert_eq!(buf[(0, 0)].fg, Theme::default().accent);

        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 2));
        KvTable::new(Theme::default())
            .rows([("device", "mic"), ("rate", "48k")])
            .keys_right(true)
            .render(buf.area, &mut buf);
        assert_eq!(rows(&buf)[1], "  rate  48k         ");
    }
}
