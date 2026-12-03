//! The which-key sheet, the overview and the prompt: one override-redirect
//! ARGB window at the bottom of a monitor, drawn as monospaced text laid
//! out by `tatami_core::sheet::compose` (the same layout as on macOS).
//! With a compositor running the sheet is a little see-through; without
//! one it is opaque. Also the outline `mark_frame` draws: four thin
//! strips around a rectangle.

use std::time::{Duration, Instant};

use tatami_core::sheet::{COLORS, Layout, compose};
use tatami_core::{MonitorInfo, OverlayContent};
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
    image: Vec<u8>,
    size: (u16, u16),
    hits: Hits,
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
        }))
    }

    fn render(
        &mut self,
        sh: &Shared,
        content: &OverlayContent,
        monitor: &MonitorInfo,
    ) -> XResult<()> {
        let vis = monitor.visible;
        let (cw, lh) = (self.ty.cell_w, self.ty.line_h);
        let cols_chars = ((vis.w * 0.9 - 2.0 * PAD as f64) / cw as f64).max(1.0) as usize;
        // A third of the screen (half for a list), minus the header line.
        let share = if content.list { 2.0 } else { 3.0 };
        let max_rows = ((vis.h / share / lh as f64) as usize).saturating_sub(1);
        let (runs, layout) = compose(content, cols_chars, max_rows);

        let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        let chars = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        let w = (chars * cw + 2 * PAD).min(usize::from(u16::MAX));
        let h = (layout.lines() * lh + 2 * PAD).min(usize::from(u16::MAX));

        // Premultiplied background, B G R A.
        let (r, g, b, a) = BACKGROUND;
        let bg = [byte(b * a), byte(g * a), byte(r * a), byte(a)];
        self.image.clear();
        self.image.reserve(4 * w * h);
        for _ in 0..w * h {
            self.image.extend_from_slice(&bg);
        }
        let (mut col, mut line) = (0, 0);
        for (style, s) in &runs {
            let (r, g, b) = COLORS[*style as usize];
            let rgb = [byte(r), byte(g), byte(b)];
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
        self.size = (w as u16, h as u16);
        self.hits = Hits {
            layout,
            commands: content.rows.iter().map(|r| r.command.clone()).collect(),
        };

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
}
