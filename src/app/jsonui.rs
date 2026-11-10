//! A detail's JSON, to browse (3.19.0, `sources::http::jsonview`): "does
//! pluck json have some coloring way to minimize things search copy
//! paste, browse" (the user). A Kludge or HTTP detail whose text holds a
//! pretty JSON block (a send, a provider's body, a history entry, a DB
//! value) is drawn a line at a time: a cursor line, a fold marker on each object
//! and array, the matches of a search, 3.18.0's colours and masks.
//!
//! The `Doc` is built when the body changes (a fingerprint of its pieces),
//! never per frame; a body that holds no block is remembered as such too.
//! A run still running is drawn as before.
//!
//! Keys (`json_keys`): Up Down PageUp PageDown Home End move the cursor
//! line; Left folds or goes to the parent (with nothing to do, back as
//! always); Right unfolds or goes to the first child; Enter folds or
//! unfolds; Ctrl+- folds all, Ctrl+= or Ctrl+0 unfolds all, Ctrl+1..4
//! folds below that depth; Ctrl+f finds (Enter or Ctrl+g next,
//! Shift+Enter or Ctrl+Shift+g previous, Esc closes); Ctrl+y copies the
//! value at the cursor, Ctrl+p its jq path (both masked, always);
//! Ctrl+Shift+e opens the block in Kludge (masked, read-only).

use super::*;
use crate::outside;
use crate::sources::http::jsonview::{self, Doc, Folds, Kind};

/// Which body a `JsonView` was built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Print {
    source: SourceId,
    id: u64,
    pieces: usize,
    bytes: usize,
}

/// The JSON view of the open detail.
pub(super) struct JsonView {
    doc: Arc<Doc>,
    folds: Folds,
    /// The find bar: what is typed, and the match gone to.
    find: Option<(String, Option<usize>)>,
    focus_find: bool,
    /// Bring the cursor line into view (centred for a match).
    scroll: Option<Align>,
    /// Last frame's scroll offset and height of the rows.
    offset: f32,
    height: f32,
}

/// The cache: the body last looked at, and its view (None: no JSON).
pub(super) type JsonCache = Option<(Print, Option<JsonView>)>;

const FONT: f32 = 12.0;

/// The body's pieces and fingerprint: Kludge's and HTTP's views only
/// (where `http::json` formats), and not while a run is still running.
fn print(source: SourceId, id: u64, body: &sources::Body) -> Option<(Print, Vec<sources::Span>)> {
    if !matches!(source, SourceId::Kludge | SourceId::Http) {
        return None;
    }
    let spans = match body {
        sources::Body::Rich {
            run: Some(sources::RunState::Running { .. }),
            ..
        } => return None,
        sources::Body::Rich { spans, .. } => spans.clone(),
        sources::Body::Text { text, .. } => vec![sources::Span::plain(text.clone())],
        _ => return None,
    };
    let p = Print {
        source,
        id,
        pieces: spans.len(),
        bytes: spans.iter().map(|s| s.text.len()).sum(),
    };
    Some((p, spans))
}

impl PluckApp {
    /// Keep the JSON view in step with the open detail (rebuilt only when
    /// its body changed).
    pub(super) fn sync_json(&mut self) {
        let Some(d) = self.detail.clone() else {
            self.json = None;
            return;
        };
        let Some((p, spans)) = self
            .detail_content()
            .and_then(|c| print(d.source, d.id, &c.body))
        else {
            self.json = None;
            return;
        };
        if self.json.as_ref().is_some_and(|(q, _)| *q == p) {
            return;
        }
        let old = self
            .json
            .take()
            .and_then(|(q, v)| v.filter(|_| q.source == p.source && q.id == p.id));
        let view = Doc::from_spans(&spans).map(|doc| {
            // The same body revealed (or masked again): folds and cursor stay.
            match old {
                Some(mut v) if v.doc.len() == doc.len() => {
                    v.doc = Arc::new(doc);
                    v
                }
                _ => JsonView {
                    folds: Folds::initial(&doc),
                    doc: Arc::new(doc),
                    find: None,
                    focus_find: false,
                    scroll: Some(Align::Min),
                    offset: 0.0,
                    height: 0.0,
                },
            }
        });
        self.json = Some((p, view));
    }

    /// The JSON view of the open detail, when it has one.
    pub(super) fn json_view(&self) -> Option<&JsonView> {
        let d = self.detail.as_ref()?;
        match &self.json {
            Some((p, Some(v))) if p.source == d.source && p.id == d.id => Some(v),
            _ => None,
        }
    }

    fn json_view_mut(&mut self) -> Option<&mut JsonView> {
        let d = self.detail.clone()?;
        match &mut self.json {
            Some((p, Some(v))) if p.source == d.source && p.id == d.id => Some(v),
            _ => None,
        }
    }

    /// The JSON view's keys, before the detail's own. True: the frame's
    /// keys are done (nothing else should act on them).
    pub(super) fn json_keys(&mut self, ctx: &egui::Context) -> bool {
        let revealed = self.revealed;
        let page = ((self.cfg.panel_rows as f32 * ROW_HEIGHT) / 16.0).max(4.0) as usize;
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let pressed = |k: Key| {
            ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                        if *key == k && modifiers.is_none())
                })
            })
        };
        let chord = |k: Key, shift: bool| editor::lead_key(ctx, k, shift);
        let mut said: Option<String> = None;
        let mut open_kludge = false;
        {
            let Some(v) = self.json_view_mut() else {
                return false;
            };
            let doc = v.doc.clone();
            // The find bar first: Esc closes it, Enter steps.
            if v.find.is_some() {
                if consume(Modifiers::NONE, Key::Escape) {
                    v.find = None;
                    return true;
                }
                if consume(Modifiers::SHIFT, Key::Enter) {
                    v.step(false, revealed);
                    return true;
                }
                if consume(Modifiers::NONE, Key::Enter) {
                    v.step(true, revealed);
                    return true;
                }
            }
            if chord(Key::F, false) {
                v.find.get_or_insert_with(|| (String::new(), None));
                v.focus_find = true;
            }
            if chord(Key::G, true) {
                v.step(false, revealed);
            }
            if chord(Key::G, false) {
                v.step(true, revealed);
            }
            // Typing in the find bar keeps Left, Right, Home and End.
            let typing = ctx.memory(|m| m.has_focus(egui::Id::new("pluck-json-find")));
            let before = v.folds.cursor;
            let mut moved = false;
            for (k, f) in [
                (Key::ArrowUp, 0),
                (Key::ArrowDown, 1),
                (Key::PageUp, 2),
                (Key::PageDown, 3),
                (Key::Home, 4),
                (Key::End, 5),
            ] {
                if !(typing && f >= 4) && consume(Modifiers::NONE, k) {
                    match f {
                        0 => v.folds.up(&doc, 1),
                        1 => v.folds.down(&doc, 1),
                        2 => v.folds.up(&doc, page),
                        3 => v.folds.down(&doc, page),
                        4 => v.folds.home(&doc),
                        _ => v.folds.end(&doc),
                    }
                    moved = true;
                }
            }
            // Left with nothing to fold or climb is the detail's Left (back).
            if !typing && pressed(Key::ArrowLeft) && v.folds.left(&doc) {
                consume(Modifiers::NONE, Key::ArrowLeft);
                moved = true;
            }
            if !typing && pressed(Key::ArrowRight) {
                consume(Modifiers::NONE, Key::ArrowRight);
                moved |= v.folds.right(&doc);
            }
            if pressed(Key::Enter)
                && matches!(
                    doc.lines.get(v.folds.cursor).map(|l| l.kind),
                    Some(Kind::Open { .. })
                )
            {
                consume(Modifiers::NONE, Key::Enter);
                v.folds.toggle(&doc, v.folds.cursor);
                moved = true;
            }
            if chord(Key::Minus, false) {
                v.folds.fold_all(&doc);
                moved = true;
            }
            if chord(Key::Equals, false) || chord(Key::Plus, false) || chord(Key::Num0, false) {
                v.folds.unfold_all();
                moved = true;
            }
            for (k, n) in [
                (Key::Num1, 1),
                (Key::Num2, 2),
                (Key::Num3, 3),
                (Key::Num4, 4),
            ] {
                if chord(k, false) {
                    v.folds.fold_depth(&doc, n);
                    moved = true;
                }
            }
            if moved || v.folds.cursor != before {
                v.scroll = Some(Align::Min);
            }
            let at = v.folds.cursor;
            if chord(Key::Y, false) {
                said = Some(match doc.value(at) {
                    Some(val) => copy(&val, &doc, at, "the value"),
                    None => "no value on this line".into(),
                });
            }
            if chord(Key::P, false) {
                said = Some(match doc.path(at) {
                    Some(p) => match paste::copy_text(&p, true) {
                        Ok(()) => format!("copied {p}"),
                        Err(e) => e,
                    },
                    None => "no path on this line".into(),
                });
            }
            if chord(Key::E, true) {
                open_kludge = true;
            }
        }
        if open_kludge {
            self.json_to_kludge(ctx);
        }
        if let Some(s) = said {
            self.say(s);
        }
        false
    }

    /// `Ctrl+Shift+e`: the block at the cursor, masked, to a private temp
    /// `.json` file, opened in Kludge where the picker says.
    fn json_to_kludge(&mut self, ctx: &egui::Context) {
        let Some(d) = self.detail.clone() else {
            return;
        };
        let Some(text) = self
            .json_view()
            .and_then(|v| v.doc.block_text(v.folds.cursor))
        else {
            return;
        };
        if !matches!(d.source, SourceId::Kludge | SourceId::Http) {
            self.say("Open in Kludge is for Kludge's and HTTP's views");
            return;
        }
        let file = match outside::dir()
            .and_then(|dir| outside::write_private(&dir, "json", "json", &format!("{text}\n")))
        {
            Ok(f) => f,
            Err(e) => {
                say!("json to kludge: {e}");
                self.say(format!("could not write the temp file: {e}"));
                return;
            }
        };
        let Some(op) = self
            .registry
            .kludge_of_mut(d.source)
            .map(|k| k.open_file(file.clone()))
        else {
            outside::remove(&file);
            return;
        };
        say!("json to kludge: {} bytes, masked", text.len());
        self.kludge_op(ctx, d.source, op);
    }

    /// The detail's rows as JSON: a marker for each object and array, the
    /// cursor line, the matches; folded lines as `{…}  3 keys`.
    pub(super) fn draw_json(&mut self, ui: &mut Ui, pal: &Palette, truncated: bool) {
        let revealed = self.revealed;
        let Some(v) = self.json_view_mut() else {
            return;
        };
        let doc = v.doc.clone();
        if let Some((query, cur)) = v.find.as_mut() {
            let ms = jsonview::find(&doc, query, revealed);
            let count = match (query.is_empty(), ms.len(), *cur) {
                (true, ..) => String::new(),
                (_, 0, _) => "no matches".into(),
                (_, n, Some(i)) => format!("{} of {n}", i.min(n - 1) + 1),
                (_, 1, None) => "1 match".into(),
                (_, n, None) => format!("{n} matches"),
            };
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Find").size(11.0).color(pal.dim));
                let id = egui::Id::new("pluck-json-find");
                let r = ui.add(
                    egui::TextEdit::singleline(query)
                        .id(id)
                        .font(FontId::proportional(12.5))
                        .text_color(pal.fg)
                        .desired_width(220.0)
                        .lock_focus(true),
                );
                if v.focus_find {
                    r.request_focus();
                    v.focus_find = false;
                }
                changed = r.changed();
                if !count.is_empty() {
                    ui.label(RichText::new(count).size(11.0).color(pal.dim));
                }
            });
            if changed {
                if let Some(f) = v.find.as_mut() {
                    f.1 = None;
                }
                v.step(true, revealed);
            }
            ui.add_space(2.0);
        }
        if truncated {
            ui.label(RichText::new("… truncated").color(pal.dim));
        }
        let query = v.find.as_ref().map(|f| f.0.clone()).unwrap_or_default();
        let hits = jsonview::find(&doc, &query, revealed);
        let cur_hit = v
            .find
            .as_ref()
            .and_then(|f| f.1)
            .and_then(|i| hits.get(i).cloned());
        let shown = v.folds.visible(&doc);
        let font = FontId::monospace(FONT);
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
        let mut area = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt("pluck-json");
        if let Some(align) = v.scroll.take()
            && let Some(row) = shown.iter().position(|&i| i == v.folds.cursor)
        {
            let y = row as f32 * row_h;
            let h = v.height.max(row_h);
            let off = match align {
                Align::Center => (y - h / 2.0).max(0.0),
                _ if y < v.offset => y,
                _ if y + row_h > v.offset + h => y + row_h - h,
                _ => v.offset,
            };
            area = area.vertical_scroll_offset(off);
        }
        let mut clicked: Option<(usize, bool)> = None;
        let cursor = v.folds.cursor;
        let out = area.show_rows(ui, row_h, shown.len(), |ui, rows| {
            for row in rows {
                let i = shown[row];
                let line = &doc.lines[i];
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(200.0), row_h),
                    Sense::click(),
                );
                if i == cursor {
                    ui.painter().rect_filled(rect, 3.0, pal.selection);
                }
                let marker = Rect::from_min_size(rect.min, egui::vec2(14.0, row_h));
                if let Kind::Open { .. } = line.kind {
                    let folded = v.folds.folded.contains(&i);
                    let c = marker.center();
                    let s = 3.5;
                    let pts = if folded {
                        vec![
                            egui::pos2(c.x - s * 0.6, c.y - s),
                            egui::pos2(c.x + s * 0.8, c.y),
                            egui::pos2(c.x - s * 0.6, c.y + s),
                        ]
                    } else {
                        vec![
                            egui::pos2(c.x - s, c.y - s * 0.6),
                            egui::pos2(c.x + s, c.y - s * 0.6),
                            egui::pos2(c.x, c.y + s * 0.8),
                        ]
                    };
                    ui.painter()
                        .add(egui::Shape::convex_polygon(pts, pal.dim, Stroke::NONE));
                }
                let job = line_job(
                    &doc,
                    i,
                    &v.folds,
                    revealed,
                    &hits,
                    cur_hit.as_ref(),
                    &font,
                    pal,
                );
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                ui.painter()
                    .galley(egui::pos2(marker.right(), rect.top() + 1.0), galley, pal.fg);
                if resp.clicked() {
                    let on_marker = resp
                        .interact_pointer_pos()
                        .is_some_and(|p| marker.contains(p));
                    clicked = Some((i, on_marker));
                }
            }
        });
        v.offset = out.state.offset.y;
        v.height = out.inner_rect.height();
        if let Some((i, on_marker)) = clicked {
            v.folds.cursor = i;
            if on_marker && matches!(doc.lines[i].kind, Kind::Open { .. }) {
                v.folds.toggle(&doc, i);
            }
        }
    }

    /// The footer's keys in a JSON view (the rest, `Ctrl+p` path and
    /// `Ctrl+Shift+e` Kludge among them, are in HTTP's Help).
    pub(super) fn json_hints(&self) -> Vec<String> {
        let m = MOD_LABEL;
        if self.json_view().is_some_and(|v| v.find.is_some()) {
            return vec!["Enter next   Shift+Enter previous   Esc close find".into()];
        }
        vec![
            "Arrows browse".to_string(),
            format!("{m}f find"),
            format!("{m}y value"),
        ]
    }
}

impl JsonView {
    #[cfg(test)]
    pub(super) fn doc(&self) -> &Arc<Doc> {
        &self.doc
    }

    #[cfg(test)]
    pub(super) fn cursor(&self) -> usize {
        self.folds.cursor
    }

    #[cfg(test)]
    pub(super) fn is_folded(&self, i: usize) -> bool {
        self.folds.folded.contains(&i)
    }

    /// Next (or previous) match: its folded parents opened, the cursor on
    /// it, centred.
    fn step(&mut self, forward: bool, revealed: bool) {
        let Some((query, cur)) = self.find.as_mut() else {
            return;
        };
        let hits = jsonview::find(&self.doc, query, revealed);
        if hits.is_empty() {
            *cur = None;
            return;
        }
        let n = hits.len();
        let next = match *cur {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            // The first at or after the cursor line.
            None => {
                let at = self.folds.cursor;
                if forward {
                    hits.iter().position(|(l, _)| *l >= at).unwrap_or(0)
                } else {
                    hits.iter().rposition(|(l, _)| *l <= at).unwrap_or(n - 1)
                }
            }
        };
        *cur = Some(next);
        let line = hits[next].0;
        let doc = self.doc.clone();
        self.folds.reveal(&doc, line);
        self.scroll = Some(Align::Center);
    }
}

/// Copy `text` (a value, masked) and say so; one from a line with a
/// secret on it stays out of the clipboard history.
fn copy(text: &str, doc: &Doc, at: usize, what: &str) -> String {
    let secret = doc.lines[at].pieces.iter().any(|p| p.secret);
    match paste::copy_text(text, !secret) {
        Ok(()) => format!("copied {what}"),
        Err(e) => e,
    }
}

/// Line `i` as shown: its pieces in their colours (secrets masked unless
/// revealed), the matches on it lit, and a folded line's tail.
#[allow(clippy::too_many_arguments)]
fn line_job(
    doc: &Doc,
    i: usize,
    folds: &Folds,
    revealed: bool,
    hits: &[(usize, std::ops::Range<usize>)],
    cur: Option<&(usize, std::ops::Range<usize>)>,
    font: &FontId,
    pal: &Palette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let lit: Vec<(std::ops::Range<usize>, bool)> = hits
        .iter()
        .filter(|(l, _)| *l == i)
        .map(|(l, r)| (r.clone(), cur.is_some_and(|c| c.0 == *l && c.1 == *r)))
        .collect();
    let mut at = 0;
    for p in &doc.lines[i].pieces {
        let color = if p.dim || (p.secret && !revealed) {
            pal.dim
        } else {
            tone_color(p.tone, pal)
        };
        let text = if p.secret && !revealed {
            sources::mask(&p.text)
        } else {
            p.text.clone()
        };
        // Split the piece where a match starts or ends.
        let end = at + text.len();
        let mut cuts = vec![at, end];
        for (r, _) in &lit {
            for b in [r.start, r.end] {
                if b > at && b < end && text.is_char_boundary(b - at) {
                    cuts.push(b);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (s, e) = (w[0], w[1]);
            let mut f = egui::TextFormat::simple(font.clone(), color);
            if let Some((_, on)) = lit.iter().find(|(r, _)| r.start <= s && e <= r.end) {
                f.background = pal.accent.gamma_multiply(if *on { 0.6 } else { 0.28 });
            }
            job.append(&text[s - at..e - at], 0.0, f);
        }
        at = end;
    }
    if folds.folded.contains(&i)
        && let Some((shut, count)) = jsonview::folded_tail(doc, i)
    {
        job.append(
            &shut,
            0.0,
            egui::TextFormat::simple(font.clone(), tone_color(sources::Tone::Punct, pal)),
        );
        job.append(&count, 0.0, egui::TextFormat::simple(font.clone(), pal.dim));
    }
    job
}
