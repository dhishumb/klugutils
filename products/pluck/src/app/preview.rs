//! A code hit's preview (3.21.0): "for kg search i get the results of the
//! line. can i get function preview or something. cause its tough to read
//! the entire path of where i found without opening it" (the user).
//!
//! While a Kludge (or HTTP) level lists code hits (`kg search`, `kg
//! symbol`, an answer's code sources), the hit under the cursor is shown
//! beside the list: below it at the usual width (the panel grows by
//! `PREVIEW_ROWS` rows), to the right of it from `WIDE` points. Its
//! header is the symbol in the accent, its kind dim, then where it is
//! (`code::place_spans`: the file's name, then `repo › dir/…/` dim); then
//! its code, coloured by the file's language, numbered from its first
//! line, the lines Kludge says the symbol holds lit, as many lines as fit
//! and a dim `… N more lines`. Enter and the code view are as in 3.20.0.
//!
//! No process per cursor move: the preview is built from what the hit
//! holds (`KludgeSource::hit_preview`: the search's snippet, or `kg
//! show`'s lines once fetched), once per hit, never per frame. A hit
//! that has a line of snippet at most (a symbol's signature, an answer's
//! source) asks for its lines once, after the cursor has rested on it
//! for `REST` (`wants_lines`); they are kept, so coming back asks
//! nothing.
//!
//! 3.40.0: Repos' code search (`/words` in a repository) shows here too
//! (`sources::Hits`, `Registry::hits_of`): the file's name, its folder
//! dim, then every fragment GitHub sent, the matched text in the accent,
//! a dim `⋯` between fragments and no line numbers (`Preview::bare`).
//!
//! 3.44.0: Browser's text results (a Google search) too: "when rendering
//! results maybe use the same background as git repo word search" (the
//! user). Their panes are laid out for the pane's width in characters
//! (`Hits::by_width`: measured when the pane is drawn, `fit_preview`, the
//! preview built again when it changes) and built again when the source
//! says what it shows changed (`Hits::stamp`: the overview or an answer
//! arrived), not per frame.

use super::*;
use crate::sources::Span;
use crate::sources::kludge::code::{self, Preview};

/// Rows the panel grows by for a preview below the list.
pub(super) const PREVIEW_ROWS: usize = 6;
/// From this panel width (points) the preview sits right of the list.
pub(super) const WIDE: f32 = 960.0;
/// How long the cursor rests on a hit before its lines are asked for.
pub(super) const REST: Duration = Duration::from_millis(400);
/// The width (characters) a preview that depends on it is first built
/// for, before the pane was drawn once (3.44.0).
pub(super) const DEFAULT_COLS: usize = 72;

/// The preview pane: shown while the level lists a code hit.
pub(super) struct PreviewState {
    /// The hit under the cursor: its source, id and whether `kg show`'s
    /// lines were here when its preview was built (None: the row is no
    /// hit).
    at: Option<(SourceId, u64, bool)>,
    preview: Option<Arc<Preview>>,
    /// 3.44.0: the pane's width in characters the preview was built for
    /// (0 before the pane was first drawn; `Hits::by_width`), and the
    /// source's `Hits::stamp` then.
    cols: usize,
    stamp: u64,
    /// When the cursor came to this row, and whether its lines were asked
    /// for.
    since: Instant,
    asked: bool,
}

impl PluckApp {
    /// Keep the preview in step with the list: none unless the open
    /// Kludge level lists a code hit; rebuilt only when the hit under the
    /// cursor changes (or its lines arrive).
    pub(super) fn sync_preview(&mut self, ctx: &egui::Context, items: &Rows) {
        let sid = match self.open_tree() {
            Some(
                s @ (SourceId::Kludge
                | SourceId::Http
                | SourceId::Repos
                | SourceId::Browser
                | SourceId::Folders),
            ) if self.detail.is_none() && self.mode == Mode::Search => s,
            _ => {
                self.preview = None;
                return;
            }
        };
        // 3.40.0: Repos' code search too (its fragments, no call).
        let Some(k) = self.registry.hits_of(sid) else {
            self.preview = None;
            return;
        };
        let hit = |r: &Row| match r {
            Row::Node {
                source,
                id,
                child: None,
                dim: false,
                ..
            } if *source == sid && k.is_hit(*id) => Some(*id),
            _ => None,
        };
        // 3.32.0: asked once per list (a big level is not walked a frame).
        let any = match self.preview_hits {
            Some((serial, any)) if serial == items.serial() => any,
            _ => {
                let any = items.iter().any(|r| hit(r).is_some());
                self.preview_hits = Some((items.serial(), any));
                any
            }
        };
        if !any {
            self.preview = None;
            return;
        }
        let cur = items.get(self.selected).and_then(hit);
        let at = cur.map(|id| (sid, id, k.has_lines(id)));
        let st = self.preview.get_or_insert_with(|| PreviewState {
            at: None,
            preview: None,
            cols: 0,
            stamp: 0,
            since: Instant::now(),
            asked: false,
        });
        // 3.44.0: built again when what the source shows changed (Browser:
        // the overview or an answer block arrived).
        let stamp = k.stamp();
        if st.at != at || st.stamp != stamp {
            // Unreleased: a Folders row is a place in a list read again
            // (a file staged): its diff is asked for again.
            let again = st.stamp != stamp && at.is_some_and(|(_, _, lines)| !lines);
            if again || st.at.map(|(s, i, _)| (s, i)) != at.map(|(s, i, _)| (s, i)) {
                st.since = Instant::now();
                st.asked = false;
            }
            let cols = if st.cols == 0 { DEFAULT_COLS } else { st.cols };
            st.preview = cur.and_then(|id| k.hit_preview_in(id, cols)).map(Arc::new);
            st.at = at;
            st.stamp = stamp;
        }
        // At rest on a hit with no lines of its own: `kg show`, once.
        let Some(id) = cur.filter(|&id| !st.asked && k.wants_lines(id)) else {
            return;
        };
        let left = REST.saturating_sub(st.since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        st.asked = true;
        let wake = self.waker(ctx);
        if sid == SourceId::Folders {
            if let Some(f) = self.registry.folders.as_mut() {
                f.open_detail(id, &wake);
            }
        } else if let Some(k) = self.registry.kludge_of_mut(sid) {
            k.open_detail(id, &wake);
        }
    }

    /// Whether the preview sits right of the list (a wide panel; 3.22.0:
    /// the expanded viewer, which is wider than `WIDE` on any screen it
    /// fits, or as wide as the compact panel where it does not).
    pub(super) fn preview_wide(&self) -> bool {
        let w = match (self.expanded(), self.frame_size) {
            (true, Some((w, _))) => w,
            (true, None) => WIDE,
            (false, _) => self.cfg.panel_width as f32,
        };
        w >= WIDE
    }

    /// The rows the panel sizes for with a preview: the list's, then the
    /// preview's below it (or, wide, at least the preview's).
    pub(super) fn preview_rows(&self, list: usize) -> Option<usize> {
        self.preview.as_ref()?;
        Some(if self.preview_wide() {
            list.max(PREVIEW_ROWS)
        } else {
            list + PREVIEW_ROWS
        })
    }

    /// The rows band cut in two for a preview: the list's part and the
    /// preview's.
    pub(super) fn preview_split(&self, band: Rect) -> Option<(Rect, Rect)> {
        self.preview.as_ref()?;
        Some(if self.preview_wide() {
            let x = band.left() + (band.width() * 0.5).round();
            (
                Rect::from_min_max(band.min, egui::pos2(x, band.bottom())),
                Rect::from_min_max(egui::pos2(x, band.top()), band.max),
            )
        } else {
            // The preview's rows, a row of the list left at the least.
            let h = (PREVIEW_ROWS as f32 * ROW_HEIGHT)
                .min(band.height() - ROW_HEIGHT)
                .max(0.0);
            let y = band.bottom() - h;
            (
                Rect::from_min_max(band.min, egui::pos2(band.right(), y)),
                Rect::from_min_max(egui::pos2(band.left(), y), band.max),
            )
        })
    }

    /// The preview pane, in `ui`'s rect: a hairline on the list's side,
    /// the header, the code.
    pub(super) fn draw_preview(&mut self, ui: &mut Ui, pal: &Palette) {
        let rect = ui.max_rect();
        let line = Stroke::new(1.0, pal.border);
        if self.preview_wide() {
            ui.painter().vline(rect.left() + 0.5, rect.y_range(), line);
        } else {
            ui.painter().hline(rect.x_range(), rect.top() + 0.5, line);
        }
        let t = self.typo();
        let inner = rect.shrink2(egui::vec2(t.pad, if t.big { t.pad } else { 6.0 }));
        let painter = ui.painter().with_clip_rect(inner);
        let dim = |t: &str| {
            let job = LayoutJob::simple_singleline(t.into(), FontId::proportional(12.0), pal.dim);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        // 3.44.0: a preview laid out for the pane's width is built again
        // when the width in characters changes.
        let mono = FontId::monospace(if t.big { t.mono } else { 11.5 });
        let cols = (inner.width() / char_width(ui, &mono, pal))
            .floor()
            .max(10.0) as usize;
        self.fit_preview(cols);
        let Some(p) = self.preview.as_ref().and_then(|s| s.preview.clone()) else {
            painter.galley(inner.min, dim("no preview"), pal.dim);
            return;
        };
        // The header: the symbol, its kind, where it is.
        let font = FontId::proportional(12.5);
        let char_w = char_width(ui, &font, pal);
        let mut job = LayoutJob {
            wrap: TextWrapping::truncate_at_width(inner.width()),
            ..Default::default()
        };
        let mut used = 0;
        if p.symbol.is_empty() {
            job.append(
                "outside any symbol   ",
                0.0,
                egui::TextFormat::simple(font.clone(), pal.dim),
            );
            used += 21;
        } else {
            let head = [
                Span::toned(&p.symbol, sources::Tone::Key),
                Span::dim(if p.kind.is_empty() {
                    "   ".to_string()
                } else {
                    format!("  {}   ", p.kind)
                }),
            ];
            used += head.iter().map(|s| s.text.chars().count()).sum::<usize>();
            append_spans(&mut job, &head, 0.0, &font, pal);
        }
        let room = ((inner.width() / char_w) as usize).saturating_sub(used);
        if let Some(place) = code::place_spans(&p.at, room) {
            append_spans(&mut job, &place, 0.0, &font, pal);
        }
        let head = ui.fonts_mut(|f| f.layout_job(job));
        let head_h = head.size().y;
        painter.galley(inner.min, head, pal.fg);
        // The code: numbered, the symbol's lines lit, clipped.
        let row_h = match t.line {
            Some(l) => l,
            None => ui.fonts_mut(|f| f.row_height(&mono)) + 1.0,
        };
        let top = inner.top() + head_h + 4.0;
        if p.lines.is_empty() {
            painter.galley(egui::pos2(inner.left(), top), dim("no preview"), pal.dim);
            return;
        }
        let fit = ((inner.bottom() - top) / row_h).floor().max(0.0) as usize;
        let (n, more) = p.fit(fit);
        let gutter = (p.first as usize + n.max(1) - 1).to_string().len();
        for (i, pieces) in p.lines.iter().take(n).enumerate() {
            let y = top + i as f32 * row_h;
            let row = Rect::from_min_size(
                egui::pos2(inner.left(), y),
                egui::vec2(inner.width(), row_h),
            );
            let lit = p.is_lit(i);
            if lit {
                painter.rect_filled(row, 3.0, pal.accent.gamma_multiply(0.16));
            }
            let mut job = LayoutJob {
                wrap: TextWrapping::truncate_at_width(inner.width()),
                ..Default::default()
            };
            // 3.40.0: Repos' fragments have no line numbers.
            if !p.bare {
                let num = (p.first as usize + i).to_string();
                job.append(
                    &format!("{num:>gutter$}  "),
                    0.0,
                    egui::TextFormat::simple(mono.clone(), if lit { pal.accent } else { pal.dim }),
                );
            }
            append_spans(&mut job, pieces, 0.0, &mono, pal);
            let g = ui.fonts_mut(|f| f.layout_job(job));
            painter.galley(egui::pos2(inner.left(), y), g, pal.fg);
        }
        if more > 0 {
            let y = top + n as f32 * row_h;
            let word = if more == 1 { "line" } else { "lines" };
            painter.galley(
                egui::pos2(inner.left(), y),
                dim(&format!("… {more} more {word}")),
                pal.dim,
            );
        }
    }

    /// The pane is `cols` characters wide: a preview that depends on the
    /// width (`Hits::by_width`) is built again for it when it changed.
    pub(super) fn fit_preview(&mut self, cols: usize) {
        let Some(st) = self.preview.as_mut() else {
            return;
        };
        if st.cols == cols {
            return;
        }
        st.cols = cols;
        let Some((sid, id, _)) = st.at else {
            return;
        };
        if let Some(k) = self.registry.hits_of(sid).filter(|k| k.by_width()) {
            st.preview = k.hit_preview_in(id, cols).map(Arc::new);
        }
    }

    /// The hit under the cursor's preview (tests).
    #[cfg(test)]
    pub(super) fn preview(&self) -> Option<Arc<Preview>> {
        self.preview.as_ref().and_then(|s| s.preview.clone())
    }

    /// Whether the preview pane shows (tests).
    #[cfg(test)]
    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }
}

/// About how wide a character of `font` is: the room a row or a header
/// has for a path, in characters (`code::place_spans`).
pub(super) fn char_width(ui: &Ui, font: &FontId, pal: &Palette) -> f32 {
    const SAMPLE: &str = "abcdefghijklmnopqrstuvwxyz/._-0123456789";
    let w = ui
        .fonts_mut(|f| f.layout_no_wrap(SAMPLE.into(), font.clone(), pal.fg))
        .size()
        .x;
    (w / SAMPLE.len() as f32).max(1.0)
}

/// The code view's header (3.20.0's, in 3.21.0's style): the symbol in
/// the accent, then the hit's place (`code::place_spans`).
pub(super) fn code_title(ui: &Ui, title: &str, label: &str, line: u32, pal: &Palette) -> LayoutJob {
    let font = FontId::proportional(15.0);
    let small = FontId::proportional(13.0);
    let mut job = LayoutJob {
        wrap: TextWrapping::truncate_at_width(ui.available_width()),
        ..Default::default()
    };
    append_spans(
        &mut job,
        &[Span::toned(title, sources::Tone::Key)],
        0.0,
        &font,
        pal,
    );
    let used = ui
        .fonts_mut(|f| f.layout_no_wrap(title.into(), font.clone(), pal.fg))
        .size()
        .x;
    let room = ((ui.available_width() - used) / char_width(ui, &small, pal)) as usize;
    if let Some(place) = code::place_spans(&format!("{label}:{line}"), room.saturating_sub(3)) {
        append_spans(&mut job, &place, 12.0, &small, pal);
    }
    job
}
