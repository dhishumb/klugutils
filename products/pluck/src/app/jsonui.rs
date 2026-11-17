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
//!
//! 3.20.0: "can the kg search also get the same treatment for coloring
//! and shortcuts" (the user). A code hit's lines (`Source::code_view`)
//! are the same view over a code `Doc` (`Doc::code`, coloured once by
//! `kludge::code`): a line-number gutter, the hit's line lit and gone
//! to, blocks folded by indentation with the same keys, and the same
//! find. Its own keys (`code_keys`): Shift with a move selects lines;
//! Ctrl+y copies the line (or the lines selected), Ctrl+p `repo/path:
//! line`, Ctrl+c all the code; Ctrl+Shift+e opens Kludge at the cursor's
//! line (the place picker, as Ctrl+Enter does at the hit's); Alt+Down and
//! Alt+Up go to the next or previous hit of the list it came from.
//!
//! 3.21.0: "some of the json formatting is missing on the cloud and other
//! tabs that show json results" (the user). The view is any source's
//! (`print`; Kludge's and HTTP's before): a body with a pretty block is
//! browsed wherever it is, and a text body that is JSON as a whole is
//! formatted here first (`http::json_text`). Not while a run runs, and
//! never for a secret that runs over lines while it is hidden (masked a
//! line at a time it would show each line's last four characters).
//! Ctrl+Shift+e from another source's JSON opens it through Kludge's own
//! menu (the place picker is a level of its tree).

use super::*;
use crate::outside;
use crate::sources::CodeView;
use crate::sources::http::{
    self,
    jsonview::{self, Doc, Folds, Kind},
};
use crate::sources::kludge::code;

/// Which body a `JsonView` was built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Print {
    source: SourceId,
    id: u64,
    pieces: usize,
    bytes: usize,
    code: Option<CodeView>,
    revealed: bool,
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
    /// Last frame's scroll offset and height of the rows, and the
    /// distance from one row to the next (3.22.0: taller expanded; 3.31.1:
    /// with the spacing `show_rows` puts between them).
    offset: f32,
    height: f32,
    row_h: f32,
    /// Where the last frame drew the rows and the cursor's line (None:
    /// not drawn), measured by the tests.
    #[cfg(test)]
    pub(super) drawn: (Rect, Option<Rect>),
    /// Code (3.20.0): where it is from; None for JSON.
    code: Option<CodeView>,
    /// Code: the other end of the lines selected (Shift with a move).
    anchor: Option<usize>,
}

/// The cache: the body last looked at, and its view (None: no JSON).
pub(super) type JsonCache = Option<(Print, Option<JsonView>)>;

const FONT: f32 = 12.0;

/// The body's fingerprint: any source's (3.21.0; Kludge's and HTTP's
/// before), not while a run is still running. A secret that runs over
/// lines (a clipboard secret, a value Kludge masked) is no document
/// while it is hidden: masked a line at a time, each line would show its
/// last four characters.
fn print(
    source: SourceId,
    id: u64,
    body: &sources::Body,
    code: Option<CodeView>,
    revealed: bool,
) -> Option<Print> {
    let (pieces, bytes) = match body {
        sources::Body::Rich {
            run: Some(sources::RunState::Running { .. }),
            ..
        } => return None,
        sources::Body::Rich { spans, .. } => {
            let hidden = !revealed
                && spans
                    .iter()
                    .any(|s| s.secret && s.text.trim_end().contains('\n'));
            if hidden {
                return None;
            }
            (spans.len(), spans.iter().map(|s| s.text.len()).sum())
        }
        sources::Body::Text { text, .. } => (1, text.len()),
        _ => return None,
    };
    Some(Print {
        source,
        id,
        pieces,
        bytes,
        code,
        revealed,
    })
}

/// The body's pieces, once its fingerprint changed: a text body that is
/// JSON as a whole formatted here (`http::json_text`, 3.21.0), as the
/// sources that know their JSON do it themselves.
fn spans_of(body: &sources::Body, code: bool) -> Vec<sources::Span> {
    match body {
        sources::Body::Rich { spans, .. } => spans.clone(),
        sources::Body::Text { text, .. } => match http::json_text(text, false) {
            Some(f) if !code => f.spans,
            _ => vec![sources::Span::plain(text.clone())],
        },
        _ => Vec::new(),
    }
}

/// A code body as a document (3.20.0): its code lines coloured by the
/// file's language (once; plain over `code::COLOUR_CAP`), what follows
/// as it came.
fn code_doc(spans: &[sources::Span], cv: &CodeView) -> Doc {
    let mut lines = jsonview::lines_of(spans);
    let n = cv.lines.min(lines.len());
    let texts: Vec<String> = lines[..n]
        .iter()
        .map(|l| l.iter().map(|p| p.text.as_str()).collect())
        .collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let coloured = code::colour(code::lang_of(&cv.file), &refs);
    lines.splice(..n, coloured);
    Doc::code(lines, n)
}

impl PluckApp {
    /// Keep the JSON view in step with the open detail (rebuilt only when
    /// its body changed).
    pub(super) fn sync_json(&mut self) {
        let Some(d) = self.detail.clone() else {
            self.json = None;
            return;
        };
        let code = self.registry.get(d.source).and_then(|s| s.code_view(d.id));
        let revealed = self.revealed;
        let Some(content) = self.detail_content() else {
            self.json = None;
            return;
        };
        let Some(p) = print(d.source, d.id, &content.body, code.clone(), revealed) else {
            self.json = None;
            return;
        };
        if self.json.as_ref().is_some_and(|(q, _)| *q == p) {
            return;
        }
        let spans = spans_of(&content.body, code.is_some());
        let old = self
            .json
            .take()
            .and_then(|(q, v)| v.filter(|_| q.source == p.source && q.id == p.id));
        let doc = match &code {
            Some(cv) => Some(code_doc(&spans, cv)),
            None => Doc::from_spans(&spans),
        };
        let view = doc.map(|doc| {
            // The same body revealed (or masked again): folds and cursor stay.
            match old {
                Some(mut v) if v.doc.len() == doc.len() && v.code == code => {
                    v.doc = Arc::new(doc);
                    v
                }
                _ => {
                    let mut folds = Folds::initial(&doc);
                    // Code opens on the hit's line, in the middle.
                    let mut scroll = Align::Min;
                    if let Some(cv) = &code {
                        let at = cv.hit.saturating_sub(cv.first) as usize;
                        folds.cursor = at.min(doc.code.saturating_sub(1));
                        scroll = Align::Center;
                    }
                    JsonView {
                        folds,
                        doc: Arc::new(doc),
                        find: None,
                        focus_find: false,
                        scroll: Some(scroll),
                        offset: 0.0,
                        height: 0.0,
                        row_h: 0.0,
                        #[cfg(test)]
                        drawn: (Rect::NOTHING, None),
                        code,
                        anchor: None,
                    }
                }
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
        // `k` with exactly Alt (or exactly Shift) held: taken before the
        // moves below, whose `consume_key` ignores extra Alt and Shift.
        let only = |k: Key, alt: bool| {
            ctx.input_mut(|i| {
                let at = i.events.iter().position(|e| {
                    matches!(e, egui::Event::Key { key, pressed: true, modifiers: m, .. }
                        if *key == k
                            && !(m.ctrl || m.command || m.mac_cmd)
                            && m.alt == alt
                            && m.shift == !alt)
                });
                at.map(|a| i.events.remove(a)).is_some()
            })
        };
        let mut said: Option<String> = None;
        let mut open_kludge = false;
        // 3.29.0: a Repos file's preview copies the file itself (Ctrl+c)
        // and opens nothing in Kludge (it is not on this Mac).
        let repos_file = self
            .detail
            .as_ref()
            .filter(|d| d.source == SourceId::Repos)
            .map(|d| d.id);
        let mut copy_file = false;
        // Code (3.20.0): Alt+Down / Alt+Up, Ctrl+Shift+e at a line.
        let mut step_hit: Option<bool> = None;
        let mut open_at: Option<u32> = None;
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
            let code = v.code.is_some();
            if code {
                // Alt+Down / Alt+Up: the next hit (a Repos file has none).
                if repos_file.is_none() {
                    if only(Key::ArrowDown, true) {
                        step_hit = Some(true);
                    } else if only(Key::ArrowUp, true) {
                        step_hit = Some(false);
                    }
                }
                // Shift with a move selects lines.
                for (k, f) in [
                    (Key::ArrowUp, 0),
                    (Key::ArrowDown, 1),
                    (Key::PageUp, 2),
                    (Key::PageDown, 3),
                    (Key::Home, 4),
                    (Key::End, 5),
                ] {
                    if !(typing && f >= 4) && only(k, false) {
                        let at = v.folds.cursor;
                        v.anchor.get_or_insert(at);
                        v.folds.go(&doc, f, page);
                        moved = true;
                    }
                }
            }
            let selecting = moved;
            for (k, f) in [
                (Key::ArrowUp, 0),
                (Key::ArrowDown, 1),
                (Key::PageUp, 2),
                (Key::PageDown, 3),
                (Key::Home, 4),
                (Key::End, 5),
            ] {
                if !(typing && f >= 4) && consume(Modifiers::NONE, k) {
                    v.folds.go(&doc, f, page);
                    v.anchor = None;
                    moved = true;
                }
            }
            if !selecting && v.folds.cursor != before {
                v.anchor = None;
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
            if let Some(cv) = v.code.clone() {
                if chord(Key::Y, false) {
                    said = Some(v.copy_lines());
                }
                if chord(Key::P, false) {
                    // A Repos file: its raw link (3.29.0).
                    let place = cv
                        .link
                        .clone()
                        .unwrap_or_else(|| format!("{}:{}", cv.label, v.line_number(&cv)));
                    said = Some(match paste::copy_text(&place, true) {
                        Ok(()) => format!("copied {place}"),
                        Err(e) => e,
                    });
                }
                // Ctrl+c: the code, not Kludge's notes below it; a Repos
                // file's own text.
                if repos_file.is_some() && chord(Key::C, false) {
                    copy_file = true;
                } else if chord(Key::C, false) {
                    let all: Vec<String> = (0..doc.code).map(|i| doc.shown(i, false)).collect();
                    let n = all.len();
                    said = Some(
                        match paste::copy_text(&format!("{}\n", all.join("\n")), true) {
                            Ok(()) => {
                                format!("copied {n} {}", if n == 1 { "line" } else { "lines" })
                            }
                            Err(e) => e,
                        },
                    );
                }
                if repos_file.is_none() && chord(Key::E, true) {
                    open_at = Some(v.line_number(&cv));
                }
            } else {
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
        }
        if let Some(id) = repos_file.filter(|_| copy_file) {
            let wake = self.waker(ctx);
            said = self
                .registry
                .repos
                .as_mut()
                .and_then(|r| r.copy_contents(id, &wake));
        }
        if let Some(s) = said {
            self.say(s);
        }
        if open_kludge {
            self.json_to_kludge(ctx);
        }
        if let Some(line) = open_at {
            self.code_to_kludge(ctx, line);
            return true;
        }
        if let Some(forward) = step_hit {
            self.step_hit(ctx, forward);
            return true;
        }
        false
    }

    /// `Ctrl+Shift+e` in code (3.20.0): `kludge <file>:<line>` where the
    /// place picker says, as `Ctrl+Enter` opens the hit's line.
    fn code_to_kludge(&mut self, ctx: &egui::Context, line: u32) {
        let Some(d) = self.detail.clone() else {
            return;
        };
        match self
            .registry
            .kludge_of(d.source)
            .and_then(|k| k.open_at(d.id, line))
        {
            Some(op) => self.kludge_op(ctx, d.source, op),
            None => self.say("Open in Kludge is for a code hit"),
        }
    }

    /// `Alt+Down` / `Alt+Up` in code (3.20.0): the next (or previous)
    /// code hit of the list the detail was opened from, its lines shown
    /// in place, the row it is selected in the list.
    pub(super) fn step_hit(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(d) = self.detail.clone() else {
            return;
        };
        let rows = self.rows();
        let target = {
            let Some(k) = self.registry.kludge_of(d.source) else {
                return;
            };
            let hit = |r: &Row| match r {
                Row::Node {
                    source,
                    id,
                    child: None,
                    dim: false,
                    ..
                } if *source == d.source && k.is_hit(*id) => Some(*id),
                _ => None,
            };
            let at = rows
                .iter()
                .position(|r| matches!(r, Row::Node { source, id, .. } if *source == d.source && *id == d.id))
                .unwrap_or(self.selected);
            let mut order: Box<dyn Iterator<Item = usize>> = if forward {
                Box::new(at + 1..rows.len())
            } else {
                Box::new((0..at.min(rows.len())).rev())
            };
            order.find_map(|i| hit(&rows[i]).map(|id| (i, id)))
        };
        match target {
            Some((i, id)) => {
                self.selected = i;
                self.scroll_to_selected = true;
                self.open_detail(ctx, d.source, id);
            }
            None => self.say(if forward {
                "no next hit: this is the last"
            } else {
                "no previous hit: this is the first"
            }),
        }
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
        // Another source's JSON (3.21.0) opens through Kludge's own menu.
        let sid = match d.source {
            SourceId::Kludge | SourceId::Http => d.source,
            _ if self.registry.kludge.is_some() => SourceId::Kludge,
            _ => {
                self.say("Open in Kludge needs Kludge (kludge was not found)");
                return;
            }
        };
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
        // The picker is a level of Kludge's tree: go there first.
        if sid != d.source {
            self.enter_view(View::open(sid, 0, true));
        }
        let Some(op) = self
            .registry
            .kludge_of_mut(sid)
            .map(|k| k.open_file(file.clone()))
        else {
            outside::remove(&file);
            return;
        };
        say!("json to kludge: {} bytes, masked", text.len());
        self.kludge_op(ctx, sid, op);
    }

    /// The detail's rows as JSON: a marker for each object and array, the
    /// cursor line, the matches; folded lines as `{…}  3 keys`.
    pub(super) fn draw_json(&mut self, ui: &mut Ui, pal: &Palette, truncated: bool) {
        let revealed = self.revealed;
        let t = self.typo();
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
        // Expanded (3.22.0): 13 pt, lines 1.35 high.
        let font = FontId::monospace(if t.big { t.mono } else { FONT });
        let row_h = match t.line {
            Some(l) => l,
            None => ui.fonts_mut(|f| f.row_height(&font)) + 2.0,
        };
        // 3.31.1: "the cursor goes beyond the screen and the view does not
        // move" (the user). `show_rows` puts the item spacing between rows,
        // so row `n` is at `n * pitch`, not `n * row_h`: reckoned without
        // it, the cursor's line was placed higher than it is drawn, and
        // the further down the file, the further it ran off the bottom.
        let pitch = row_h + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt("pluck-json");
        if let Some(align) = v.scroll.take()
            && let Some(row) = shown.iter().position(|&i| i == v.folds.cursor)
        {
            let y = row as f32 * pitch;
            // Before the first frame has measured the rows: the room the
            // area is about to take.
            let h = if v.height > 0.0 {
                v.height
            } else {
                ui.available_height()
            }
            .max(row_h);
            let off = match align {
                Align::Center => (y + row_h / 2.0 - h / 2.0).max(0.0),
                _ if y < v.offset => y,
                _ if y + row_h > v.offset + h => y + row_h - h,
                _ => v.offset,
            };
            area = area.vertical_scroll_offset(off);
        }
        let mut clicked: Option<(usize, bool)> = None;
        let cursor = v.folds.cursor;
        // Code (3.20.0): the gutter's width, the hit's line, the lines
        // selected.
        let gutter = v.code.as_ref().map(|cv| {
            let last = cv.first as usize + doc.code.saturating_sub(1);
            last.to_string().len()
        });
        let hit_row = v
            .code
            .as_ref()
            .map(|cv| cv.hit.saturating_sub(cv.first) as usize)
            .filter(|&h| h < doc.code);
        let selected = v.anchor.map(|_| v.selection());
        #[cfg(test)]
        let mut cursor_rect = None;
        let out = area.show_rows(ui, row_h, shown.len(), |ui, rows| {
            for row in rows {
                let i = shown[row];
                let line = &doc.lines[i];
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(200.0), row_h),
                    Sense::click(),
                );
                if hit_row == Some(i) {
                    ui.painter()
                        .rect_filled(rect, 3.0, pal.accent.gamma_multiply(0.16));
                }
                if selected.is_some_and(|(lo, hi)| (lo..=hi).contains(&i)) {
                    ui.painter()
                        .rect_filled(rect, 0.0, pal.selection.gamma_multiply(0.6));
                }
                if i == cursor {
                    ui.painter().rect_filled(rect, 3.0, pal.selection);
                    #[cfg(test)]
                    {
                        cursor_rect = Some(rect);
                    }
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
                let mut job = LayoutJob::default();
                // A code line's number (the lines after the code: blank).
                if let (Some(w), Some(cv)) = (gutter, v.code.as_ref()) {
                    let num = if i < doc.code {
                        (cv.first as usize + i).to_string()
                    } else {
                        String::new()
                    };
                    let color = if hit_row == Some(i) {
                        pal.accent
                    } else {
                        pal.dim
                    };
                    job.append(
                        &format!("{num:>w$}  "),
                        0.0,
                        egui::TextFormat::simple(font.clone(), color),
                    );
                }
                line_job(
                    &mut job,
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
        v.row_h = pitch;
        #[cfg(test)]
        {
            v.drawn = (out.inner_rect, cursor_rect);
        }
        if let Some((i, on_marker)) = clicked {
            v.folds.cursor = i;
            v.anchor = None;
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
        // A Repos file (3.29.0).
        if self.code_view().is_some()
            && self
                .detail
                .as_ref()
                .is_some_and(|d| d.source == SourceId::Repos)
        {
            return vec![
                format!("{m}f find"),
                format!("{m}y line"),
                format!("{m}p raw link"),
                "Shift+Enter on GitHub".into(),
            ];
        }
        // Code (3.20.0); the rest are in the code index's Help.
        if self.code_view().is_some() {
            return vec![
                format!("{m}f find"),
                format!("{m}y line"),
                format!("{m}p path"),
                format!("{m}Shift+e Kludge here"),
                "Alt+Down next hit".into(),
            ];
        }
        vec![
            "Arrows browse".to_string(),
            format!("{m}f find"),
            format!("{m}y value"),
        ]
    }
}

impl JsonView {
    /// Whether the last frame drew the cursor's line whole inside the
    /// rows' area (3.31.1, measured in tests).
    #[cfg(test)]
    pub(super) fn cursor_on_screen(&self) -> bool {
        let (area, cursor) = self.drawn;
        cursor.is_some_and(|c| c.top() >= area.top() - 0.5 && c.bottom() <= area.bottom() + 0.5)
    }

    /// Last frame's scroll offset (3.31.1, measured in tests).
    #[cfg(test)]
    pub(super) fn offset(&self) -> f32 {
        self.offset
    }

    /// Whole lines the last frame showed without scrolling (3.22.0's
    /// "room to read", measured in tests).
    #[cfg(test)]
    pub(super) fn lines_shown(&self) -> usize {
        if self.row_h <= 0.0 {
            0
        } else {
            (self.height / self.row_h).floor() as usize
        }
    }
}

impl PluckApp {
    /// The open detail's code view (3.20.0), when it is code.
    pub(super) fn code_view(&self) -> Option<&CodeView> {
        self.json_view().and_then(|v| v.code.as_ref())
    }
}

impl JsonView {
    #[cfg(test)]
    pub(super) fn doc(&self) -> &Arc<Doc> {
        &self.doc
    }

    #[cfg(test)]
    pub(super) fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    /// The lines selected (Shift with a move), else the cursor's: first
    /// and last.
    fn selection(&self) -> (usize, usize) {
        let c = self.folds.cursor;
        let a = self.anchor.unwrap_or(c);
        (a.min(c), a.max(c))
    }

    /// Code: the file's line number at the cursor; on a line below the
    /// code (Kludge's notes), the hit's.
    fn line_number(&self, cv: &CodeView) -> u32 {
        let c = self.folds.cursor;
        if c < self.doc.code {
            cv.first + c as u32
        } else {
            cv.hit
        }
    }

    /// `Ctrl+y` in code: the cursor's line, or the lines selected.
    fn copy_lines(&self) -> String {
        let (lo, hi) = self.selection();
        let lines: Vec<String> = (lo..=hi.min(self.doc.len().saturating_sub(1)))
            .map(|i| self.doc.shown(i, false))
            .collect();
        let n = lines.len();
        let mut text = lines.join("\n");
        if n > 1 {
            text.push('\n');
        }
        match paste::copy_text(&text, true) {
            Ok(()) if n == 1 => match &self.code {
                Some(cv) if lo < self.doc.code => format!("copied line {}", cv.first + lo as u32),
                _ => "copied the line".into(),
            },
            Ok(()) => format!("copied {n} lines"),
            Err(e) => e,
        }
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
    job: &mut LayoutJob,
    doc: &Doc,
    i: usize,
    folds: &Folds,
    revealed: bool,
    hits: &[(usize, std::ops::Range<usize>)],
    cur: Option<&(usize, std::ops::Range<usize>)>,
    font: &FontId,
    pal: &Palette,
) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> sources::Body {
        sources::Body::Text {
            text: t.into(),
            truncated: false,
        }
    }

    #[test]
    fn any_sources_body_with_json_is_a_document_but_no_hidden_secret_over_lines() {
        // 3.21.0: the gate is any source's, Issei's and Artifactory's too.
        for source in [SourceId::Issei, SourceId::Artifactory, SourceId::Clipboard] {
            let body = text("{\"ok\":true,\"n\":[1,2]}");
            let p = print(source, 1, &body, None, false).expect("fingerprinted");
            let spans = spans_of(&body, false);
            let doc = Doc::from_spans(&spans).expect("a text body that is JSON is formatted");
            assert_eq!(doc.shown(1, false), "  \"ok\": true,");
            assert_eq!(spans[3].tone, sources::Tone::Key, "{spans:?}");
            // The fingerprint is the body's, so a frame formats nothing.
            assert_eq!(print(source, 1, &body, None, false), Some(p));
        }
        // Text that is not JSON stays as it is (no document).
        assert!(Doc::from_spans(&spans_of(&text("plain {"), false)).is_none());
        // Code (3.20.0) is never formatted as JSON.
        assert_eq!(spans_of(&text("{\"a\":1}"), true).len(), 1);
        // A run still running: none.
        let running = sources::Body::Rich {
            spans: vec![sources::Span::plain("{\n}\n")],
            truncated: false,
            run: Some(sources::RunState::Running {
                since: std::time::Instant::now(),
            }),
        };
        assert_eq!(print(SourceId::Kludge, 1, &running, None, false), None);
        // A secret over lines: none while hidden, one revealed (and the
        // reveal changes the fingerprint: the view is built again).
        let secret = sources::Body::Rich {
            spans: vec![sources::Span::secret("{\n  \"k\": \"fake-v-000011\"\n}")],
            truncated: false,
            run: None,
        };
        assert_eq!(print(SourceId::Clipboard, 7, &secret, None, false), None);
        assert!(print(SourceId::Clipboard, 7, &secret, None, true).is_some());
        // A secret on one line (a formatted body's masked piece): fine.
        let piece = sources::Body::Rich {
            spans: vec![
                sources::Span::plain("{\n  \"token\": \""),
                sources::Span::secret("fake-t-000012"),
                sources::Span::plain("\"\n}\n"),
            ],
            truncated: false,
            run: None,
        };
        assert!(print(SourceId::Http, 3, &piece, None, false).is_some());
    }
}
