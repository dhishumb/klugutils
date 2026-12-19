//! The which-key sheet, the overview and the prompt: one override-redirect
//! ARGB window at the bottom of a monitor, drawn as monospaced text laid
//! out by `tatami_core::sheet::compose` (the same layout as on macOS).
//! The info sheet, when its content carries a view, is drawn instead from
//! `tatami_core::info::compose`: text and filled rectangles (bars, history
//! columns) on the same grid of cells. With a compositor running the sheet is a little see-through; without
//! one it is opaque. Also the outline `mark_frame` draws: four thin
//! strips around a rectangle.

use std::time::{Duration, Instant};

use tatami_core::sheet::{COLORS, Layout, Style, compose};
use tatami_core::{MonitorInfo, OverlayContent};
use tatami_core::{idle, info};
use tatami_protocol::Rect;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{
    ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
    Gcontext, ImageFormat, VisualClass, Window, WindowClass,
};

use crate::font::Type;
use crate::wm::{Shared, XResult};

const FONT_PX: f32 = 16.0;
const PAD: usize = 14;
const BOTTOM_GAP: f64 = 24.0;
/// Background (r, g, b, a), as on macOS.
const BACKGROUND: (f64, f64, f64, f64) = (0.11, 0.11, 0.13, 0.84);
/// Outline thickness and colour (the sheet's accent).
const MARK: u32 = 3;
const MARK_PIXEL: u32 = 0xFF73_B8FF;

/// What a click needs: where the text is and which row is where.
#[derive(Default)]
struct Hits {
    layout: Layout,
    commands: Vec<Vec<String>>,
}

struct Sheet {
    win: Window,
    gc: Gcontext,
    depth: u8,
    ty: Type,
    /// The pixels last sent, kept for an expose while the sheet is up:
    /// up to a third of the monitor at four bytes a pixel.
    image: Vec<u8>,
    size: (u16, u16),
    hits: Hits,
    /// Last drawn.
    used: Instant,
}

#[derive(Default)]
pub(crate) struct Overlay {
    sheet: Option<Sheet>,
    /// No font, or no window: said once, then the sheet stays off.
    broken: bool,
    last: Option<(OverlayContent, MonitorInfo)>,
    marks: Option<[Window; 4]>,
    pill: Pill,
}

/// The status pill: with no bar, the only sign of a sticky mode (which
/// holds the keyboard) or of the workspace just switched to. One line at
/// the bottom of the monitor, up only while there is something to say.
#[derive(Default)]
struct Pill {
    sheet: Option<Sheet>,
    /// The status text as the core last set it (`[2] RESIZE`).
    text: String,
    /// Up until then (a workspace toast); `None` with `up`: until the
    /// text says otherwise.
    until: Option<Instant>,
    up: bool,
}

/// How long the workspace toast stays.
const TOAST: Duration = Duration::from_millis(700);

/// `[ws] rest` split into the workspace part and whatever follows it.
fn status_parts(text: &str) -> (&str, &str) {
    match text.split_once(']') {
        Some((ws, rest)) => (ws.trim_start_matches('['), rest.trim()),
        None => ("", text.trim()),
    }
}

/// What the pill should do when the status goes from `old` to `new`:
/// stay up while there is more than a workspace to show, flash on a
/// workspace change, otherwise come down.
#[derive(Debug, PartialEq, Eq)]
enum PillChange {
    Sticky,
    Toast,
    Down,
    Keep,
}

fn pill_change(old: &str, new: &str) -> PillChange {
    let ((ows, _), (nws, nrest)) = (status_parts(old), status_parts(new));
    if !nrest.is_empty() {
        PillChange::Sticky
    } else if !old.is_empty() && ows != nws {
        PillChange::Toast
    } else if old != new {
        PillChange::Down
    } else {
        PillChange::Keep
    }
}

fn byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn style_rgb(style: Style) -> [u8; 3] {
    let (r, g, b) = COLORS[style as usize];
    [byte(r), byte(g), byte(b)]
}

/// `image` as a `w` × `h` sheet of the background colour.
fn background(image: &mut Vec<u8>, w: usize, h: usize) {
    // Premultiplied, B G R A.
    let (r, g, b, a) = BACKGROUND;
    let bg = [byte(b * a), byte(g * a), byte(r * a), byte(a)];
    image.clear();
    image.reserve(4 * w * h);
    for _ in 0..w * h {
        image.extend_from_slice(&bg);
    }
}

/// Blend `rgba` over the pixels `x0..x1` × `y0..y1` of a premultiplied
/// BGRA buffer `stride` pixels wide; what falls outside it is dropped.
fn fill(
    buf: &mut [u8],
    stride: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    rgba: (f64, f64, f64, f64),
) {
    let rows = buf.len() / (4 * stride.max(1));
    let (r, g, b, a) = rgba;
    let src = [b * a, g * a, r * a, a].map(|v| v.clamp(0.0, 1.0) * 255.0);
    for y in y0..y1.min(rows) {
        for x in x0..x1.min(stride) {
            let at = 4 * (y * stride + x);
            for (i, s) in src.iter().enumerate() {
                let d = f64::from(buf[at + i]);
                buf[at + i] = (s + d * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// The info sheet's drawing (`info::compose`) painted into `image`, on
/// the sheet's background with its padding; its size in pixels.
fn info_image(ty: &mut Type, image: &mut Vec<u8>, d: &info::Drawing) -> (usize, usize) {
    let (cw, lh) = (ty.cell_w as f32, ty.line_h as f32);
    let max = usize::from(u16::MAX);
    let w = (d.cols * ty.cell_w + 2 * PAD).min(max);
    let h = ((d.lines * lh).ceil() as usize + 2 * PAD).min(max);
    background(image, w, h);
    let px = |v: f32, unit: f32| PAD + (v * unit).round().max(0.0) as usize;
    for op in &d.ops {
        match op {
            info::Op::Rect {
                x,
                y,
                w: rw,
                h: rh,
                paint,
            } => {
                let (x0, y0) = (px(*x, cw), px(*y, lh));
                // At least a pixel each way: a sliver is still a sign.
                let x1 = px(x + rw, cw).max(x0 + 1);
                let y1 = px(y + rh, lh).max(y0 + 1);
                fill(image, w, (x0, y0, x1, y1), info::FILLS[*paint as usize]);
            }
            info::Op::Text { x, y, style, text } => {
                let (mut cx, cy) = (px(*x, cw), px(*y, lh));
                let rgb = style_rgb(*style);
                for c in text.chars() {
                    ty.draw(image, w, cx, cy, c, rgb);
                    cx += ty.cell_w;
                }
            }
        }
    }
    (w, h)
}

impl Sheet {
    fn new(sh: &Shared) -> XResult<Option<Self>> {
        let Some(ty) = Type::system(FONT_PX) else {
            tracing::warn!("no monospace font found (fc-match monospace): no key sheet");
            return Ok(None);
        };
        let conn = &sh.conn;
        let screen = &conn.setup().roots[sh.screen];
        // A 32-bit TrueColor visual gives the sheet an alpha channel.
        let argb = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id);
        let (depth, visual) = match argb {
            Some(v) => (32, v),
            None => (screen.root_depth, screen.root_visual),
        };
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, sh.root, visual)?;
        let win = conn.generate_id()?;
        conn.create_window(
            depth,
            win,
            sh.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0)
                .border_pixel(0)
                .colormap(colormap)
                .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS),
        )?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, win, &CreateGCAux::new())?;
        Ok(Some(Self {
            win,
            gc,
            depth,
            ty,
            image: Vec::new(),
            size: (0, 0),
            hits: Hits::default(),
            used: Instant::now(),
        }))
    }

    /// Not on screen and not drawn for a day: its pixels and the text
    /// it has not used go (`tatami_core::idle`). The next show draws it
    /// whole, as it always does.
    fn sweep(&mut self, up: bool, now: Instant) {
        if up {
            return;
        }
        if idle::unused(self.used, now) && self.image.capacity() > 0 {
            self.image = Vec::new();
        }
        self.ty.sweep(now);
    }

    fn render(
        &mut self,
        sh: &Shared,
        content: &OverlayContent,
        monitor: &MonitorInfo,
    ) -> XResult<()> {
        let now = Instant::now();
        self.used = now;
        self.ty.at(now);
        let vis = monitor.visible;
        let (cw, lh) = (self.ty.cell_w, self.ty.line_h);
        let cols_chars = ((vis.w * 0.9 - 2.0 * PAD as f64) / cw as f64).max(1.0) as usize;
        // A third of the screen (half for a list), minus the header line.
        let share = if content.list { 2.0 } else { 3.0 };
        let max_rows = ((vis.h / share / lh as f64) as usize).saturating_sub(1);

        let (w, h) = if let Some(view) = &content.info {
            // The info sheet: bars and history drawn, nothing to click.
            let d = info::compose(view, cols_chars, max_rows);
            self.hits = Hits::default();
            info_image(&mut self.ty, &mut self.image, &d)
        } else {
            let (runs, layout) = compose(content, cols_chars, max_rows);
            let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
            let chars = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
            let w = (chars * cw + 2 * PAD).min(usize::from(u16::MAX));
            let h = (layout.lines() * lh + 2 * PAD).min(usize::from(u16::MAX));
            background(&mut self.image, w, h);
            let (mut col, mut line) = (0, 0);
            for (style, s) in &runs {
                let rgb = style_rgb(*style);
                for c in s.chars() {
                    if c == '\n' {
                        (col, line) = (0, line + 1);
                        continue;
                    }
                    self.ty
                        .draw(&mut self.image, w, PAD + col * cw, PAD + line * lh, c, rgb);
                    col += 1;
                }
            }
            self.hits = Hits {
                layout,
                commands: content.rows.iter().map(|r| r.command.clone()).collect(),
            };
            (w, h)
        };
        self.size = (w as u16, h as u16);

        let x = vis.x + (vis.w - w as f64) / 2.0;
        let y = vis.y + vis.h - h as f64 - BOTTOM_GAP;
        sh.conn.configure_window(
            self.win,
            &sh.on_top(
                self.win,
                ConfigureWindowAux::new()
                    .x(x.round() as i32)
                    .y(y.round() as i32)
                    .width(w as u32)
                    .height(h as u32),
            ),
        )?;
        sh.conn.map_window(self.win)?;
        self.paint(sh)
    }

    /// Send the image, in bands that fit one request each.
    fn paint(&self, sh: &Shared) -> XResult<()> {
        let (w, h) = (usize::from(self.size.0), usize::from(self.size.1));
        if w == 0 || h == 0 || self.image.len() != 4 * w * h {
            return Ok(());
        }
        let band = ((sh.conn.maximum_request_bytes().saturating_sub(64)) / (4 * w)).clamp(1, h);
        for (i, rows) in self.image.chunks(4 * w * band).enumerate() {
            sh.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.win,
                self.gc,
                w as u16,
                (rows.len() / (4 * w)) as u16,
                0,
                (i * band) as i16,
                0,
                self.depth,
                rows,
            )?;
        }
        Ok(())
    }

    fn command_at(&self, x: i16, y: i16) -> Option<Vec<String>> {
        let col = usize::try_from(i32::from(x) - PAD as i32).ok()? / self.ty.cell_w;
        let line = usize::try_from(i32::from(y) - PAD as i32).ok()? / self.ty.line_h;
        let i = self.hits.layout.row_at(line, col)?;
        self.hits.commands.get(i).filter(|c| !c.is_empty()).cloned()
    }
}

impl Overlay {
    pub fn show(&mut self, sh: &Shared, content: Option<&OverlayContent>, monitor: &MonitorInfo) {
        let Some(content) = content else {
            if self.last.take().is_some()
                && let Some(s) = &self.sheet
            {
                let _ = sh.conn.unmap_window(s.win);
            }
            return;
        };
        self.pill_down(sh);
        if self
            .last
            .as_ref()
            .is_some_and(|(c, m)| c == content && m == monitor)
        {
            return;
        }
        if self.sheet.is_none() && !self.broken {
            match Sheet::new(sh) {
                Ok(Some(s)) => self.sheet = Some(s),
                Ok(None) => self.broken = true,
                Err(e) => {
                    tracing::warn!("key sheet: {e}");
                    self.broken = true;
                }
            }
        }
        let Some(sheet) = self.sheet.as_mut() else {
            return;
        };
        if let Err(e) = sheet.render(sh, content, monitor) {
            tracing::warn!("key sheet: {e}");
        }
        self.last = Some((content.clone(), monitor.clone()));
    }

    /// `w` is the sheet's window (its events are ours, not a client's).
    pub fn owns(&self, w: Window) -> bool {
        self.sheet.as_ref().is_some_and(|s| s.win == w)
    }

    /// Repaint whichever of our windows was uncovered.
    pub fn expose(&self, sh: &Shared, w: Window) -> bool {
        let sheets = [
            (&self.sheet, self.last.is_some()),
            (&self.pill.sheet, self.pill.up),
        ];
        for (s, up) in sheets {
            if let Some(s) = s
                && s.win == w
            {
                if up {
                    let _ = s.paint(sh);
                }
                return true;
            }
        }
        false
    }

    /// The command of the row under a click, if it has one.
    pub fn click(&self, x: i16, y: i16) -> Option<Vec<String>> {
        self.sheet.as_ref()?.command_at(x, y)
    }

    /// When the pill must be looked at again (`tick`), if it is a toast.
    pub fn due(&self) -> Option<Instant> {
        self.pill.until
    }

    /// The status text changed; `due` says when to look again.
    pub fn status(&mut self, sh: &Shared, text: &str, monitor: &MonitorInfo) {
        let change = pill_change(&self.pill.text, text);
        self.pill.text = text.to_string();
        match change {
            PillChange::Keep => return,
            PillChange::Down => {
                self.pill_down(sh);
                return;
            }
            PillChange::Sticky => self.pill.until = None,
            PillChange::Toast => self.pill.until = Some(Instant::now() + TOAST),
        }
        // The sheet says more than the pill could; it has the floor.
        if self.last.is_some() {
            return;
        }
        if self.pill.sheet.is_none() && !self.broken {
            match Sheet::new(sh) {
                Ok(Some(s)) => self.pill.sheet = Some(s),
                Ok(None) => self.broken = true,
                Err(e) => {
                    tracing::warn!("status pill: {e}");
                    self.broken = true;
                }
            }
        }
        if let Some(sheet) = self.pill.sheet.as_mut() {
            let content = OverlayContent {
                title: text.to_string(),
                ..OverlayContent::default()
            };
            if let Err(e) = sheet.render(sh, &content, monitor) {
                tracing::debug!("status pill: {e}");
            }
            self.pill.up = true;
        }
    }

    fn pill_down(&mut self, sh: &Shared) {
        self.pill.until = None;
        if std::mem::take(&mut self.pill.up)
            && let Some(s) = &self.pill.sheet
        {
            let _ = sh.conn.unmap_window(s.win);
        }
    }

    /// The hourly sweep (`tatami_core::idle`). A sheet on screen is in
    /// use, whatever its stamps say, and is left alone.
    pub fn sweep(&mut self, now: Instant) {
        let up = self.last.is_some();
        if let Some(s) = self.sheet.as_mut() {
            s.sweep(up, now);
        }
        let up = self.pill.up;
        if let Some(s) = self.pill.sheet.as_mut() {
            s.sweep(up, now);
        }
    }

    /// Take an expired toast down.
    pub fn tick(&mut self, sh: &Shared, now: Instant) {
        if self.pill.until.is_some_and(|t| t <= now) {
            self.pill_down(sh);
        }
    }

    /// Outline `frame` (or take the outline down).
    pub fn mark(&mut self, sh: &Shared, frame: Option<Rect>) -> XResult<()> {
        let Some(f) = frame else {
            for w in self.marks.iter().flatten() {
                sh.conn.unmap_window(*w)?;
            }
            return Ok(());
        };
        let marks = match self.marks {
            Some(m) => m,
            None => {
                let mut m = [0; 4];
                for w in &mut m {
                    *w = sh.conn.generate_id()?;
                    sh.conn.create_window(
                        x11rb::COPY_DEPTH_FROM_PARENT,
                        *w,
                        sh.root,
                        0,
                        0,
                        1,
                        1,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        x11rb::COPY_FROM_PARENT,
                        &CreateWindowAux::new()
                            .override_redirect(1)
                            .background_pixel(MARK_PIXEL),
                    )?;
                }
                *self.marks.insert(m)
            }
        };
        let t = f64::from(MARK);
        // Top, bottom, left, right.
        let strips = [
            (f.x, f.y, f.w, t),
            (f.x, f.y + f.h - t, f.w, t),
            (f.x, f.y, t, f.h),
            (f.x + f.w - t, f.y, t, f.h),
        ];
        for (w, (x, y, sw, shh)) in marks.into_iter().zip(strips) {
            sh.conn.configure_window(
                w,
                &sh.on_top(
                    w,
                    ConfigureWindowAux::new()
                        .x(x.round() as i32)
                        .y(y.round() as i32)
                        .width(sw.round().max(1.0) as u32)
                        .height(shh.round().max(1.0) as u32),
                ),
            )?;
            sh.conn.map_window(w)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_is_up_only_while_there_is_something_to_say() {
        use PillChange::*;
        // A sticky mode (or a failure text) keeps it up; leaving the
        // mode takes it down; a workspace switch flashes it; the first
        // status of all, and a repeat, do nothing.
        assert_eq!(pill_change("[1]", "[1] RESIZE"), Sticky);
        assert_eq!(pill_change("[1] RESIZE", "[1] RESIZE"), Sticky);
        assert_eq!(pill_change("[1] RESIZE", "[1]"), Down);
        assert_eq!(pill_change("[1]", "[2]"), Toast);
        assert_eq!(pill_change("", "[1]"), Down);
        assert_eq!(pill_change("[1]", "[1]"), Keep);
        assert_eq!(
            status_parts("[2] MOVE · restore 1/3"),
            ("2", "MOVE · restore 1/3")
        );
    }

    #[test]
    fn fill_blends_inside_the_buffer_only() {
        let (w, h) = (4, 3);
        let mut buf = vec![0u8; 4 * w * h];
        fill(&mut buf, w, (1, 1, 9, 9), (1.0, 0.0, 0.0, 1.0));
        // B G R A: red, opaque, from (1, 1) to the edges; nothing else.
        assert_eq!(&buf[4 * (w + 1)..4 * (w + 2)], &[0, 0, 255, 255]);
        assert_eq!(&buf[4 * (2 * w + 3)..], &[0, 0, 255, 255]);
        assert_eq!(&buf[..4 * (w + 1)], &[0u8; 20][..]);
        // Half see-through over it: half of each.
        fill(&mut buf, w, (1, 1, 2, 2), (0.0, 0.0, 1.0, 0.5));
        assert_eq!(&buf[4 * (w + 1)..4 * (w + 2)], &[128, 0, 128, 255]);
    }

    /// What the shipped `scripts/sysinfo.sh` prints, with two history
    /// lines a little way in and one bar in each colour.
    fn sample() -> info::Drawing {
        let text = "host\tmegabox  ·  up 18 days\n\
            cpu\t34%  ·  52°C  ·  load 0.4 0.3 0.2\n\
            ram\t18.2 / 31.3 GiB\n\
            disk\t412G / 580G  (71%)\n\
            vram\t6900 / 8000 MiB\n\
            gtt\t15.1 / 16 GiB\n\
            volume\t50%  muted\n\
            enp5s0\t192.168.1.24\n\
            wlan0\t192.168.1.31  ·  home\n\
            podman\t1 running\n\
            aalpaca\tserving\n\
            time\t19:52  ·  Saturday 5 December 2026\n";
        let t0 = Instant::now();
        let mut h = info::History::default();
        for i in 0..info::HISTORY as u64 {
            let wave = |base: f64, amp: f64| base + amp * ((i as f64) / 4.0).sin();
            let s = format!(
                "cpu\t{:.0}%\nram\t{:.1} / 31.3 GiB\n",
                wave(40.0, 35.0).max(1.0),
                wave(18.0, 2.0)
            );
            h.record(&info::parse(&s), t0 + Duration::from_secs(i));
        }
        info::compose(&info::view(&info::parse(text), &h), 160, 30)
    }

    #[test]
    fn the_info_sheet_draws_bars_in_their_colours() {
        // Needs a system font; a machine without one has no sheet either.
        let Some(mut ty) = Type::system(FONT_PX) else {
            return;
        };
        let d = sample();
        let mut image = Vec::new();
        let (w, h) = info_image(&mut ty, &mut image, &d);
        assert_eq!(image.len(), 4 * w * h);
        let pixel = |x: usize, y: usize| {
            let at = 4 * (y * w + x);
            [image[at + 2], image[at + 1], image[at]]
        };
        let rgb = |p: info::Paint| {
            let (r, g, b, _) = info::FILLS[p as usize];
            [byte(r), byte(g), byte(b)]
        };
        // The middle of the start of each bar is its level's colour.
        let mut seen = Vec::new();
        for op in &d.ops {
            if let info::Op::Rect {
                x,
                y,
                w: rw,
                h: rh,
                paint,
            } = *op
                && paint != info::Paint::Track
                && rw > 1.0
            {
                let px = PAD + ((x + 0.5) * ty.cell_w as f32) as usize;
                let py = PAD + ((y + rh / 2.0) * ty.line_h as f32) as usize;
                assert_eq!(pixel(px, py), rgb(paint), "{op:?}");
                seen.push(paint);
            }
        }
        for p in [info::Paint::Normal, info::Paint::Warn, info::Paint::Crit] {
            assert!(seen.contains(&p), "{p:?} in {seen:?}");
        }
        if let Some(path) = std::env::var_os("TATAMI_INFO_PNG") {
            std::fs::write(path, png(&image, w, h)).unwrap();
        }
    }

    /// A premultiplied BGRA buffer as an RGB PNG over black (stored, not
    /// compressed): a picture of the sheet for a person to look at.
    fn png(bgra: &[u8], w: usize, h: usize) -> Vec<u8> {
        fn crc(data: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in data {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        0xEDB8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&crc(&body).to_be_bytes());
        }
        let mut raw = Vec::with_capacity(h * (1 + 3 * w));
        for y in 0..h {
            raw.push(0);
            for x in 0..w {
                let at = 4 * (y * w + x);
                raw.extend_from_slice(&[bgra[at + 2], bgra[at + 1], bgra[at]]);
            }
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, b) in blocks.iter().enumerate() {
            z.push(u8::from(i + 1 == blocks.len()));
            z.extend_from_slice(&(b.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
            z.extend_from_slice(b);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &v in &raw {
            a = (a + u32::from(v)) % 65521;
            b = (b + a) % 65521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&(w as u32).to_be_bytes());
        ihdr.extend_from_slice(&(h as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }
}
