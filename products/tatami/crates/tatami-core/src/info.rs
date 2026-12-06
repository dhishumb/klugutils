//! The `info` sheet's model, the pure half of its drawing. The command
//! prints `label<TAB>value[<TAB>hint]` lines; `parse` reads them
//! leniently and within caps, `view` sorts them into a header (host,
//! uptime, clock), bars (a value with a "used / total" pair or a
//! percentage, with a short history for some) and plain rows, and
//! `compose` lays that out on a grid of character cells and lines as text
//! and filled rectangles, so a backend only scales and paints. Nothing
//! here can fail: a line it does not understand is a plain row.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::sheet::{Style, truncate, width};

/// At most this many rows are read from the output; the rest is dropped.
pub const MAX_ROWS: usize = 64;
/// A line is cut to this many characters before it is split.
const MAX_LINE: usize = 300;
const LABEL_MAX: usize = 24;
const VALUE_MAX: usize = 120;
/// Samples kept per history line: a minute at the default refresh.
pub const HISTORY: usize = 60;
/// History lines kept at most (rows flagged for one beyond this get none).
const MAX_SERIES: usize = 8;
const MAX_BARS: usize = 16;
/// A bar turns amber at this share, red at the next.
pub const WARN: f64 = 0.75;
pub const CRIT: f64 = 0.90;

/// What a row's optional third field asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hint {
    /// Infer: a bar if the value measures, history for `cpu` and `ram`.
    Auto,
    Bar,
    History,
    Plain,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub hint: Hint,
}

/// Printable characters only (a stray escape or carriage return would be
/// drawn as a box), at most `max`.
fn clean(s: &str, max: usize) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).collect();
    truncate(t.trim(), max)
}

/// The command's output as rows: one per non-blank line, `label<TAB>value`
/// and an optional `<TAB>hint`; a line without a tab is a value with no
/// label. At most `MAX_ROWS`, each line cut to `MAX_LINE` characters.
/// Output that is not text (NULs, or bytes that were not UTF-8 in more
/// than one character in ten) is one row that says so, not a screenful
/// of boxes.
pub fn parse(text: &str) -> Vec<Row> {
    let (mut all, mut bad) = (0usize, 0usize);
    for c in text.chars().take(MAX_ROWS * MAX_LINE) {
        all += 1;
        bad += usize::from(c == '\u{FFFD}' || c == '\0');
    }
    if bad * 10 > all {
        return vec![Row {
            label: "info".to_string(),
            value: "the command's output is not text".to_string(),
            hint: Hint::Plain,
        }];
    }
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .take(MAX_ROWS)
        .map(|l| {
            let l: String = l.chars().take(MAX_LINE).collect();
            let mut f = l.split('\t');
            let first = f.next().unwrap_or_default();
            let Some(value) = f.next() else {
                return Row {
                    label: String::new(),
                    value: clean(first, VALUE_MAX),
                    hint: Hint::Auto,
                };
            };
            let hint = match f.next().map(|h| h.trim().to_ascii_lowercase()).as_deref() {
                Some("bar") => Hint::Bar,
                Some("history") => Hint::History,
                Some("plain") => Hint::Plain,
                _ => Hint::Auto,
            };
            Row {
                label: clean(first, LABEL_MAX),
                value: clean(value, VALUE_MAX),
                hint,
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tok {
    /// A number standing on its own (not part of a word, an address or a
    /// version), with the unit written right after it, if any.
    Num(f64, Option<f64>),
    /// A unit standing alone ("31.3 GiB").
    Unit(f64),
    Slash,
    Pct,
    /// Anything else: a word, punctuation, a number glued to a word.
    Other,
}

/// What a unit multiplies by; `%` is a plain count.
fn unit(s: &str) -> Option<f64> {
    const K: f64 = 1024.0;
    Some(match s.to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "k" | "ki" | "kib" => K,
        "kb" => 1e3,
        "m" | "mi" | "mib" => K * K,
        "mb" => 1e6,
        "g" | "gi" | "gib" => K * K * K,
        "gb" => 1e9,
        "t" | "ti" | "tib" => K * K * K * K,
        "tb" => 1e12,
        _ => return None,
    })
}

/// The value as numbers, units, slashes and percent signs; spaces dropped.
fn tokens(s: &str) -> Vec<Tok> {
    let cs: Vec<char> = s.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '.' || c == '_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' {
            out.push(Tok::Slash);
            i += 1;
        } else if c == '%' {
            out.push(Tok::Pct);
            i += 1;
        } else if c.is_ascii_digit() {
            let glued = i > 0 && word(cs[i - 1]);
            let start = i;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            let num: String = cs[start..i].iter().collect();
            let letters = i;
            while i < cs.len() && cs[i].is_alphabetic() {
                i += 1;
            }
            let suffix: String = cs[letters..i].iter().collect();
            let after_ok = i >= cs.len() || !word(cs[i]);
            let value = num.parse::<f64>().ok().filter(|v| v.is_finite());
            let unit = if suffix.is_empty() {
                Some(None)
            } else {
                unit(&suffix).map(Some)
            };
            match (value, unit) {
                (Some(v), Some(u)) if !glued && after_ok && !num.ends_with('.') => {
                    out.push(Tok::Num(v, u));
                }
                _ => out.push(Tok::Other),
            }
        } else if c.is_alphabetic() {
            let start = i;
            while i < cs.len() && word(cs[i]) {
                i += 1;
            }
            let w: String = cs[start..i].iter().collect();
            out.push(unit(&w).map_or(Tok::Other, Tok::Unit));
        } else {
            out.push(Tok::Other);
            i += 1;
        }
    }
    out
}

/// How full a value says something is, 0..=1: the first "a / b" pair
/// (units optional, on either side or both; a side without one takes the
/// other's), else the first "N%". `None` for anything else.
pub fn measure(value: &str) -> Option<f64> {
    let t = tokens(value);
    // A number and the unit after it, at `i`: (value in base units or
    // `None` for no unit, multiplier, next index).
    let num_at = |i: usize| -> Option<(f64, Option<f64>, usize)> {
        let Some(&Tok::Num(v, u)) = t.get(i) else {
            return None;
        };
        match (u, t.get(i + 1)) {
            (None, Some(&Tok::Unit(m))) => Some((v, Some(m), i + 2)),
            (None, Some(Tok::Pct)) => Some((v, Some(1.0), i + 2)),
            _ => Some((v, u, i + 1)),
        }
    };
    for i in 0..t.len() {
        let Some((a, ua, j)) = num_at(i) else {
            continue;
        };
        if i > 0 && t[i - 1] == Tok::Slash || t.get(j) != Some(&Tok::Slash) {
            continue;
        }
        let Some((b, ub, k)) = num_at(j + 1) else {
            continue;
        };
        // "5/12/2026" is a date, not a share.
        if t.get(k) == Some(&Tok::Slash) {
            continue;
        }
        let (ma, mb) = match (ua, ub) {
            (Some(x), Some(y)) => (x, y),
            (Some(x), None) | (None, Some(x)) => (x, x),
            (None, None) => (1.0, 1.0),
        };
        let total = b * mb;
        if total > 0.0 {
            return Some((a * ma / total).clamp(0.0, 1.0));
        }
    }
    t.windows(2).find_map(|w| match w {
        [Tok::Num(v, None), Tok::Pct] => Some((v / 100.0).clamp(0.0, 1.0)),
        _ => None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Normal,
    Warn,
    Crit,
}

pub fn level(fraction: f64) -> Level {
    if fraction >= CRIT {
        Level::Crit
    } else if fraction >= WARN {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// Where a row goes on the sheet.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Host,
    Uptime,
    Clock,
    Bar { fraction: f64, history: bool },
    Plain,
}

fn kind(row: &Row) -> Kind {
    let label = row.label.to_ascii_lowercase();
    if row.hint == Hint::Auto {
        match label.as_str() {
            "host" | "hostname" => return Kind::Host,
            "uptime" | "up" => return Kind::Uptime,
            "time" | "date" | "clock" => return Kind::Clock,
            _ => {}
        }
    }
    if row.hint == Hint::Plain {
        return Kind::Plain;
    }
    match measure(&row.value) {
        Some(fraction) => Kind::Bar {
            fraction,
            history: row.hint == Hint::History
                || row.hint == Hint::Auto
                    && matches!(label.as_str(), "cpu" | "ram" | "mem" | "memory"),
        },
        None => Kind::Plain,
    }
}

/// The recent shares of the rows that keep a history, while the sheet is
/// open; the sheet drops it when it closes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    series: Vec<(String, VecDeque<(Instant, f32)>)>,
}

impl History {
    /// Add this sample's share for every history row in `rows`.
    pub fn record(&mut self, rows: &[Row], now: Instant) {
        for row in rows {
            let Kind::Bar {
                fraction,
                history: true,
            } = kind(row)
            else {
                continue;
            };
            let key = row.label.to_ascii_lowercase();
            let i = match self.series.iter().position(|(k, _)| *k == key) {
                Some(i) => i,
                None if self.series.len() < MAX_SERIES => {
                    self.series.push((key, VecDeque::with_capacity(HISTORY)));
                    self.series.len() - 1
                }
                None => continue,
            };
            let s = &mut self.series[i].1;
            if s.len() == HISTORY {
                s.pop_front();
            }
            s.push_back((now, fraction as f32));
        }
    }

    /// The samples kept for `label`, oldest first.
    pub fn samples(&self, label: &str) -> Vec<f32> {
        let key = label.to_ascii_lowercase();
        self.series
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, s)| s.iter().map(|&(_, f)| f).collect())
            .unwrap_or_default()
    }

    fn span(&self, label: &str) -> Duration {
        let key = label.to_ascii_lowercase();
        self.series
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, s)| Some(s.back()?.0.saturating_duration_since(s.front()?.0)))
            .unwrap_or_default()
    }
}

/// "last minute" and the like for a history that covers `span`.
pub fn span_text(span: Duration) -> String {
    let s = span.as_secs_f64().round() as u64;
    match s {
        0..2 => String::new(),
        2..50 => format!("last {s} s"),
        50..=75 => "last minute".to_string(),
        _ => format!("last {} min", (s + 30) / 60),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spark {
    /// Oldest first, at most `HISTORY`.
    pub samples: Vec<f32>,
    pub span: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub label: String,
    /// The value as the command printed it, shown beside the bar.
    pub text: String,
    pub fraction: f64,
    pub level: Level,
    pub history: Option<Spark>,
}

/// The sheet sorted out: what goes in the header, the bars, the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InfoView {
    pub host: String,
    /// Under the host: its uptime and whatever else its row said.
    pub sub: String,
    pub clock: String,
    pub bars: Vec<Bar>,
    /// `(label, value)`, in the order printed.
    pub plain: Vec<(String, String)>,
}

/// The parts of a `·`-separated value, trimmed, empty ones dropped.
fn parts(value: &str) -> impl Iterator<Item = &str> {
    value.split('·').map(str::trim).filter(|p| !p.is_empty())
}

fn join(acc: &mut String, s: &str, sep: &str) {
    if !s.is_empty() {
        if !acc.is_empty() {
            acc.push_str(sep);
        }
        acc.push_str(s);
    }
}

/// Sort `rows` into the sheet's parts; `history` gives the bars that keep
/// one their samples.
pub fn view(rows: &[Row], history: &History) -> InfoView {
    let mut v = InfoView::default();
    for row in rows {
        match kind(row) {
            Kind::Host if v.host.is_empty() => {
                let mut p = parts(&row.value);
                v.host = p.next().unwrap_or_default().to_string();
                for rest in p {
                    join(&mut v.sub, rest, "   ");
                }
            }
            Kind::Uptime => join(&mut v.sub, &row.value, "   "),
            Kind::Clock => join(&mut v.clock, &row.value, "   "),
            Kind::Bar {
                fraction,
                history: h,
            } if v.bars.len() < MAX_BARS => v.bars.push(Bar {
                label: row.label.to_uppercase(),
                text: row.value.clone(),
                fraction,
                level: level(fraction),
                history: h.then(|| Spark {
                    samples: history.samples(&row.label),
                    span: span_text(history.span(&row.label)),
                }),
            }),
            _ => v.plain.push((row.label.clone(), row.value.clone())),
        }
    }
    v
}

/// The colour of a rectangle; `FILLS` has the (r, g, b, a) of each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    /// The empty part of a bar.
    Track,
    Normal,
    Warn,
    Crit,
}

/// (r, g, b, a) per `Paint`, in its order: the sheet's accent for a bar
/// that is fine, amber and red as it fills up.
pub const FILLS: [(f64, f64, f64, f64); 4] = [
    (0.90, 0.90, 0.92, 0.12),
    (0.45, 0.72, 1.0, 1.0),
    (0.98, 0.72, 0.28, 1.0),
    (0.97, 0.36, 0.36, 1.0),
];

fn paint(l: Level) -> Paint {
    match l {
        Level::Normal => Paint::Normal,
        Level::Warn => Paint::Warn,
        Level::Crit => Paint::Crit,
    }
}

/// One thing to draw. `x` and `w` are in character cells, `y` and `h` in
/// lines, from the top-left of the sheet's text area.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Text {
        x: f32,
        y: f32,
        style: Style,
        text: String,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        paint: Paint,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    /// Width in cells (never under `MIN_COLS` unless the screen is), so
    /// a value that grows by a digit does not make the sheet jump.
    pub cols: usize,
    /// Height in lines.
    pub lines: f32,
    pub ops: Vec<Op>,
}

/// The sheet is at least this many cells wide when the screen allows.
pub const MIN_COLS: usize = 60;
const BAR_COLS: usize = 24;
const GAP: usize = 2;
/// Between the columns of plain rows.
const COL_GAP: usize = 4;
const BAR_LABEL_MAX: usize = 8;
const BAR_TEXT_MAX: usize = 56;
const PLAIN_LABEL_MAX: usize = 16;
const PLAIN_VALUE_MAX: usize = 48;
/// A bar is this tall in a line of its own, centred.
const BAR_H: f32 = 0.56;
/// Space between the header and the rest, and between bar groups.
const SECTION_GAP: f32 = 0.6;
const GROUP_GAP: f32 = 0.5;

fn text(ops: &mut Vec<Op>, x: usize, y: f32, style: Style, s: &str) {
    if !s.is_empty() {
        ops.push(Op::Text {
            x: x as f32,
            y,
            style,
            text: s.to_string(),
        });
    }
}

fn rect(ops: &mut Vec<Op>, x: f32, y: f32, w: f32, h: f32, paint: Paint) {
    if w > 0.0 && h > 0.0 {
        ops.push(Op::Rect { x, y, w, h, paint });
    }
}

/// `v` laid out at most `cols_chars` wide and, past the header, at most
/// `max_lines` tall: bars and their history lines first, then the plain
/// rows, in two columns when they fit; what does not fit is left out.
pub fn compose(v: &InfoView, cols_chars: usize, max_lines: usize) -> Drawing {
    let cols_chars = cols_chars.max(1);
    let max_lines = max_lines as f32;
    let label_w = v
        .bars
        .iter()
        .map(|b| width(&b.label))
        .max()
        .unwrap_or(0)
        .clamp(3, BAR_LABEL_MAX);
    let bar_text_w = v.bars.iter().map(|b| width(&b.text)).max().unwrap_or(0);
    let bars_w = label_w + GAP + BAR_COLS + GAP + bar_text_w.min(BAR_TEXT_MAX);
    let key_w = v
        .plain
        .iter()
        .map(|(k, _)| width(k))
        .max()
        .unwrap_or(0)
        .min(PLAIN_LABEL_MAX);
    // A plain row's width with its value cut to `max`: one of two columns
    // (`PLAIN_VALUE_MAX`), or alone on its line (a long message, whole).
    let cell = |k: &str, val: &str, max: usize| {
        let k = if k.is_empty() { 0 } else { key_w + GAP };
        k + width(val).min(max)
    };
    let widest = |max| {
        v.plain
            .iter()
            .map(|(k, x)| cell(k, x, max))
            .max()
            .unwrap_or(0)
    };
    let plain_cell = widest(PLAIN_VALUE_MAX);
    let header_w = width(&v.host).max(4) + GAP + width(&v.clock);
    let content = header_w
        .max(widest(VALUE_MAX))
        .max(if v.bars.is_empty() { 0 } else { bars_w });
    let cols = content.max(MIN_COLS).min(cols_chars);
    let mut ops = Vec::new();

    // Header: host left (or the sheet's name), clock right; under the
    // host its uptime. The clock keeps its place, the host gives way.
    let host = if v.host.is_empty() { "info" } else { &v.host };
    let clock = truncate(
        &v.clock,
        cols.saturating_sub(width(host).min(16) + GAP).max(1),
    );
    let host = truncate(host, cols.saturating_sub(width(&clock) + GAP).max(1));
    text(&mut ops, 0, 0.0, Style::Title, &host);
    text(&mut ops, cols - width(&clock), 0.0, Style::Desc, &clock);
    let mut y = 1.0;
    if !v.sub.is_empty() {
        text(&mut ops, 0, y, Style::Dim, &truncate(&v.sub, cols));
        y += 1.0;
    }

    // Bars: label, bar, the value beside it; a history line under some.
    let bar_cols = BAR_COLS
        .min(cols.saturating_sub(label_w + 2 * GAP + 6))
        .max(6);
    let (bx, tx) = (label_w + GAP, label_w + GAP + bar_cols + GAP);
    let text_room = cols.saturating_sub(tx);
    for (i, b) in v.bars.iter().enumerate() {
        let gap = if i == 0 { SECTION_GAP } else { 0.0 };
        let need = gap + if b.history.is_some() { 2.0 } else { 1.0 };
        if y + need > max_lines + 1.0 {
            break;
        }
        y += gap;
        text(&mut ops, 0, y, Style::Dim, &truncate(&b.label, label_w));
        let top = y + (1.0 - BAR_H) / 2.0;
        rect(
            &mut ops,
            bx as f32,
            top,
            bar_cols as f32,
            BAR_H,
            Paint::Track,
        );
        // Anything above zero shows at least a sliver.
        let fill = if b.fraction > 0.0 {
            (b.fraction as f32 * bar_cols as f32).max(0.15)
        } else {
            0.0
        };
        rect(&mut ops, bx as f32, top, fill, BAR_H, paint(b.level));
        text(&mut ops, tx, y, Style::Desc, &truncate(&b.text, text_room));
        y += 1.0;
        if let Some(s) = &b.history {
            // One slot per sample across the bar's width, newest on the
            // right, each a column as tall as its share.
            let slot = bar_cols as f32 / HISTORY as f32;
            let n = s.samples.len().min(HISTORY);
            let base = y + 0.9;
            for (k, &f) in s.samples[s.samples.len() - n..].iter().enumerate() {
                let x = bx as f32 + (HISTORY - n + k) as f32 * slot;
                let h = (f.clamp(0.0, 1.0) * 0.8).max(0.05);
                rect(
                    &mut ops,
                    x,
                    base - h,
                    slot * 0.75,
                    h,
                    paint(level(f64::from(f))),
                );
            }
            text(&mut ops, tx, y, Style::Dim, &truncate(&s.span, text_room));
            y += 1.0;
            if v.bars.get(i + 1).is_some() {
                y += GROUP_GAP;
            }
        }
    }

    // Plain rows, two columns when two fit side by side.
    if !v.plain.is_empty() {
        y += SECTION_GAP;
        let room = (max_lines + 1.0 - y).floor().max(0.0) as usize;
        let two = v.plain.len() > 1 && 2 * plain_cell + COL_GAP <= cols;
        let ncols = if two { 2 } else { 1 };
        let per_col = v.plain.len().div_ceil(ncols).min(room);
        let col_w = if two { plain_cell } else { cols };
        for (i, (k, val)) in v.plain.iter().enumerate() {
            let (c, r) = (i / per_col.max(1), i % per_col.max(1));
            if per_col == 0 || c >= ncols {
                break;
            }
            let (x, ly) = (c * (plain_cell + COL_GAP), y + r as f32);
            let mut vx = x;
            if !k.is_empty() {
                text(&mut ops, x, ly, Style::Dim, &truncate(k, key_w));
                vx += key_w + GAP;
            }
            let val_room = (x + col_w).min(cols).saturating_sub(vx);
            text(&mut ops, vx, ly, Style::Desc, &truncate(val, val_room));
        }
        y += per_col as f32;
        if per_col == 0 {
            y -= SECTION_GAP;
        }
    }
    Drawing {
        cols,
        lines: y,
        ops,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the shipped `scripts/sysinfo.sh` printed on megabox.
    const SYSINFO: &str = "host\tmegabox  ·  up 18 days\n\
        cpu\t34%  ·  52°C  ·  load 0.4 0.3 0.2\n\
        ram\t18.2 / 31.3 GiB\n\
        disk\t412G / 580G  (71%)\n\
        gpu\tvram 2100 / 8000 MiB  ·  gtt 0.3 / 16 GiB\n\
        enp5s0\t192.168.1.24\n\
        wlan0\t192.168.1.31  ·  home\n\
        volume\t50%  muted\n\
        podman\t1 running\n\
        aalpaca\tserving\n\
        time\t19:52  ·  Saturday 5 December 2026\n";

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-3)
    }

    #[test]
    fn every_shape_the_shipped_script_prints_measures() {
        assert!(close(measure("34%  ·  52°C  ·  load 0.4 0.3 0.2"), 0.34));
        assert!(close(measure("18.2 / 31.3 GiB"), 18.2 / 31.3));
        assert!(close(measure("412G / 580G  (71%)"), 412.0 / 580.0));
        // Two pairs: the first is the bar.
        assert!(close(
            measure("vram 2100 / 8000 MiB  ·  gtt 0.3 / 16 GiB"),
            2100.0 / 8000.0
        ));
        assert!(close(measure("50%  muted"), 0.5));
        assert!(close(measure("100%"), 1.0));
        assert!(close(measure("7.5% busy"), 0.075));
    }

    #[test]
    fn mixed_units_are_converted() {
        assert!(close(measure("512M / 2G"), 0.25));
        assert!(close(measure("512 MiB / 2 GiB"), 0.25));
        assert!(close(measure("1.5GiB/3072MiB"), 0.5));
        // Decimal and binary differ: 1 GB of 1 GiB.
        assert!(close(measure("1 GB / 1 GiB"), 1e9 / 1_073_741_824.0));
        // A side without a unit takes the other's.
        assert!(close(measure("300 / 1200 KiB"), 0.25));
        assert!(close(measure("3 / 4"), 0.75));
    }

    #[test]
    fn what_is_not_a_share_does_not_measure() {
        for v in [
            "",
            "serving",
            "1 running",
            "192.168.1.24",
            "192.168.1.24/24",
            "12/05/2026",
            "↓ 1.2 MB/s ↑ 0.3 MB/s",
            "enp5s0",
            "x86/64",
            "v1.2.3 / 4",
            "0 / 0 GiB",
            "load 0.4 0.3 0.2",
            "19:52  ·  Saturday 5 December 2026",
            "52°C",
            "%",
            "/",
            "1/",
            "/2",
            "4 cores / 8 threads",
        ] {
            assert_eq!(measure(v), None, "{v:?}");
        }
        // Past full is full; nothing is below empty.
        assert!(close(measure("250%"), 1.0));
        assert!(close(measure("9 / 8 GiB"), 1.0));
    }

    #[test]
    fn levels_turn_amber_then_red() {
        assert_eq!(level(0.0), Level::Normal);
        assert_eq!(level(0.749), Level::Normal);
        assert_eq!(level(0.75), Level::Warn);
        assert_eq!(level(0.899), Level::Warn);
        assert_eq!(level(0.90), Level::Crit);
        assert_eq!(level(1.0), Level::Crit);
        assert_eq!(level(measure("29 / 32 GiB").unwrap()), Level::Crit);
        assert_eq!(level(measure("80%").unwrap()), Level::Warn);
    }

    #[test]
    fn parse_reads_labels_values_and_hints() {
        let rows = parse("cpu\t34%\thistory\n\nplain line\nx\ty\tPLAIN\nz\t1/2\tbogus\n  \n");
        let hints: Vec<Hint> = rows.iter().map(|r| r.hint).collect();
        assert_eq!(hints, [Hint::History, Hint::Auto, Hint::Plain, Hint::Auto]);
        assert_eq!(rows[1].label, "");
        assert_eq!(rows[1].value, "plain line");
        assert_eq!((rows[2].label.as_str(), rows[2].value.as_str()), ("x", "y"));
    }

    #[test]
    fn parse_caps_rows_lines_and_garbage() {
        let many: String = (0..5000).map(|i| format!("r{i}\t{i}%\n")).collect();
        assert_eq!(parse(&many).len(), MAX_ROWS);
        let huge = format!("big\t{}\n", "9".repeat(1_000_000));
        let r = parse(&huge);
        assert_eq!(r.len(), 1);
        assert!(width(&r[0].value) <= VALUE_MAX);
        let label = format!("{}\tv", "L".repeat(500));
        assert!(width(&parse(&label)[0].label) <= LABEL_MAX);
        // Control characters go; invalid text that was decoded lossily stays readable.
        let r = parse("a\x1b[31m\tred\x1b[0m\r\nnaïve caf\u{FFFD}\u{7} au lait\n");
        assert_eq!(r[0].label, "a[31m");
        assert_eq!(r[0].value, "red[0m");
        assert_eq!(r[1].value, "naïve caf\u{FFFD} au lait");
        // Binary output is one row that says so.
        let noise: String = (0..3000u32)
            .map(|i| if i % 3 == 0 { '\u{FFFD}' } else { 'x' })
            .collect();
        for junk in [noise.as_str(), "cpu\t1%\0\0\0\0\0\0"] {
            let r = parse(junk);
            assert_eq!(r.len(), 1, "{junk:?}");
            assert_eq!(r[0].value, "the command's output is not text");
            assert_eq!(r[0].hint, Hint::Plain);
        }
        // Nothing to read is nothing to show.
        assert!(parse("").is_empty() && parse("\n\n \t \n").len() <= 1);
    }

    #[test]
    fn the_shipped_scripts_output_becomes_header_bars_and_rows() {
        let rows = parse(SYSINFO);
        let mut h = History::default();
        let t0 = Instant::now();
        h.record(&rows, t0);
        let v = view(&rows, &h);
        assert_eq!(v.host, "megabox");
        assert_eq!(v.sub, "up 18 days");
        assert_eq!(v.clock, "19:52  ·  Saturday 5 December 2026");
        let bars: Vec<(&str, Level, bool)> = v
            .bars
            .iter()
            .map(|b| (b.label.as_str(), b.level, b.history.is_some()))
            .collect();
        assert_eq!(
            bars,
            [
                ("CPU", Level::Normal, true),
                ("RAM", Level::Normal, true),
                ("DISK", Level::Normal, false),
                ("GPU", Level::Normal, false),
                ("VOLUME", Level::Normal, false),
            ]
        );
        // The rest of a two-pair value stays as text beside its bar.
        assert_eq!(v.bars[3].text, "vram 2100 / 8000 MiB  ·  gtt 0.3 / 16 GiB");
        assert_eq!(v.bars[0].history.as_ref().unwrap().samples, [0.34]);
        let plain: Vec<&str> = v.plain.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(plain, ["enp5s0", "wlan0", "podman", "aalpaca"]);
    }

    #[test]
    fn the_new_scripts_hinted_output_reads_the_same_way() {
        // scripts/sysinfo.sh from this change on: hints, VRAM and GTT
        // as rows of their own, the clock as the mock-up has it.
        let text = "host\tmegabox  ·  up 18 days\n\
            cpu\t34%  ·  52°C  ·  load 0.4 0.3 0.2\thistory\n\
            ram\t18.2 / 31.3 GiB\thistory\n\
            disk\t412G / 580G  (71%)\n\
            vram\t2.1 / 8.0 GiB\tbar\n\
            gtt\t0.3 / 16 GiB\tbar\n\
            volume\t50%  muted\n\
            enp5s0\t192.168.1.24\tplain\n\
            podman\t1 running\tplain\n\
            time\tSaturday 5 December   19:52\n";
        let rows = parse(text);
        let mut h = History::default();
        h.record(&rows, Instant::now());
        let v = view(&rows, &h);
        assert_eq!(
            (v.host.as_str(), v.clock.as_str()),
            ("megabox", "Saturday 5 December   19:52")
        );
        let bars: Vec<(&str, bool)> = v
            .bars
            .iter()
            .map(|b| (b.label.as_str(), b.history.is_some()))
            .collect();
        assert_eq!(
            bars,
            [
                ("CPU", true),
                ("RAM", true),
                ("DISK", false),
                ("VRAM", false),
                ("GTT", false),
                ("VOLUME", false)
            ]
        );
        assert_eq!(v.bars[0].text, "34%  ·  52°C  ·  load 0.4 0.3 0.2");
        assert_eq!(v.plain.len(), 2);
    }

    #[test]
    fn hints_override_inference() {
        let rows = parse(
            "host\tbox\tplain\nvolume\t50%\tplain\nload\t3 / 8\thistory\ncpu\t34%\tbar\nnote\tnothing\tbar\n",
        );
        let mut h = History::default();
        h.record(&rows, Instant::now());
        let v = view(&rows, &h);
        // A hinted `host` is an ordinary row; `plain` keeps a share as text;
        // `history` gives any bar one, `bar` gives cpu none; a bar hint
        // on a value that does not measure is a plain row, not an error.
        assert_eq!(v.host, "");
        let bars: Vec<(&str, bool)> = v
            .bars
            .iter()
            .map(|b| (b.label.as_str(), b.history.is_some()))
            .collect();
        assert_eq!(bars, [("LOAD", true), ("CPU", false)]);
        let plain: Vec<&str> = v.plain.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(plain, ["host", "volume", "note"]);
    }

    #[test]
    fn history_fills_drops_the_oldest_and_caps_its_lines() {
        let t0 = Instant::now();
        let mut h = History::default();
        for i in 0..HISTORY + 5 {
            let pct = i % 100;
            h.record(
                &parse(&format!("CPU\t{pct}%\ndisk\t50%\n")),
                t0 + Duration::from_secs(i as u64),
            );
        }
        let s = h.samples("cpu");
        assert_eq!(s.len(), HISTORY);
        assert!((s[0] - 0.05).abs() < 1e-6, "the five oldest are gone");
        assert!((s[HISTORY - 1] - 0.64).abs() < 1e-6);
        assert!(h.samples("disk").is_empty(), "no history for disk");
        assert_eq!(span_text(h.span("cpu")), "last minute");
        // A row that stops measuring keeps what it had.
        h.record(&parse("cpu\t?"), t0);
        assert_eq!(h.samples("cpu").len(), HISTORY);
        // No more than MAX_SERIES lines.
        let rows: String = (0..20).map(|i| format!("s{i}\t1%\thistory\n")).collect();
        h.record(&parse(&rows), t0);
        assert_eq!(h.series.len(), MAX_SERIES);
    }

    #[test]
    fn span_text_reads_naturally() {
        let s = Duration::from_secs;
        assert_eq!(span_text(s(0)), "");
        assert_eq!(span_text(s(12)), "last 12 s");
        assert_eq!(span_text(s(59)), "last minute");
        assert_eq!(span_text(s(118)), "last 2 min");
    }

    fn texts(d: &Drawing) -> Vec<(f32, f32, &str)> {
        d.ops
            .iter()
            .filter_map(|o| match o {
                Op::Text { x, y, text, .. } => Some((*x, *y, text.as_str())),
                Op::Rect { .. } => None,
            })
            .collect()
    }

    fn rects(d: &Drawing) -> Vec<(f32, f32, f32, f32, Paint)> {
        d.ops
            .iter()
            .filter_map(|o| match *o {
                Op::Rect { x, y, w, h, paint } => Some((x, y, w, h, paint)),
                Op::Text { .. } => None,
            })
            .collect()
    }

    #[test]
    fn compose_lays_out_the_mock_up() {
        let rows = parse(SYSINFO);
        let mut h = History::default();
        let t0 = Instant::now();
        for i in 0..3 {
            h.record(&rows, t0 + Duration::from_secs(i));
        }
        let d = compose(&view(&rows, &h), 200, 40);
        assert!(d.cols >= MIN_COLS && d.cols <= 200);
        let t = texts(&d);
        // Header: host top left, clock top right, uptime under the host.
        assert_eq!(t[0], (0.0, 0.0, "megabox"));
        let clock = t.iter().find(|x| x.2.starts_with("19:52")).unwrap();
        assert_eq!(clock.0 as usize + width(clock.2), d.cols);
        assert!(t.contains(&(0.0, 1.0, "up 18 days")));
        // Every bar: a track and a fill as wide as its share.
        let r = rects(&d);
        let tracks: Vec<_> = r.iter().filter(|x| x.4 == Paint::Track).collect();
        assert_eq!(tracks.len(), 5);
        let disk = r
            .iter()
            .find(|x| x.4 == Paint::Normal && (x.2 - 412.0 / 580.0 * 24.0).abs() < 1e-3);
        assert!(disk.is_some(), "{r:?}");
        // History columns under cpu and ram, three each, at the right end.
        let bar_right = tracks[0].0 + tracks[0].2;
        let cols: Vec<_> = r
            .iter()
            .filter(|x| x.4 == Paint::Normal && x.2 < 1.0)
            .collect();
        assert_eq!(cols.len(), 6);
        assert!(cols.iter().all(|c| c.0 + c.2 <= bar_right + 1e-3));
        // The plain rows go last, two columns, labels aligned.
        let last_bar_y = tracks.last().unwrap().1;
        let en = t.iter().find(|x| x.2 == "enp5s0").unwrap();
        let pod = t.iter().find(|x| x.2 == "aalpaca").unwrap();
        assert!(en.1 > last_bar_y && en.0 == 0.0 && pod.0 > 0.0);
        assert!(d.lines >= pod.1 + 1.0);
        // Nothing is drawn past the width.
        for (x, _, s) in &t {
            assert!(*x as usize + width(s) <= d.cols, "{s:?}");
        }
    }

    #[test]
    fn compose_fits_small_screens_and_drops_what_does_not_fit() {
        let rows = parse(SYSINFO);
        let v = view(&rows, &History::default());
        let d = compose(&v, 30, 4);
        assert_eq!(d.cols, 30);
        for (x, _, s) in texts(&d) {
            assert!(x as usize + width(s) <= 30, "{s:?}");
        }
        assert!(d.lines <= 2.0 + 4.0 + SECTION_GAP, "{}", d.lines);
        // Nothing at all is still a sheet: its name and no rows.
        let d = compose(&InfoView::default(), 100, 10);
        assert_eq!(texts(&d), [(0.0, 0.0, "info")]);
        assert_eq!(d.lines, 1.0);
        // A row alone on its line (an error, say) is shown whole when it fits.
        let msg = "`~/sysinfo.sh`: exit status: 127  sh: ~/sysinfo.sh: not found";
        let d = compose(
            &view(&parse(&format!("info\t{msg}")), &History::default()),
            200,
            10,
        );
        assert!(texts(&d).iter().any(|t| t.2 == msg), "{:?}", texts(&d));
        // A full share draws red to the end; an empty one no fill.
        let v = view(&parse("a\t95%\nb\t0%"), &History::default());
        let r = rects(&compose(&v, 100, 10));
        assert!(
            r.iter()
                .any(|x| x.4 == Paint::Crit && (x.2 - 0.95 * 24.0).abs() < 1e-3)
        );
        assert_eq!(r.len(), 3, "two tracks, one fill: {r:?}");
    }
}
