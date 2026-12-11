//! The note editor's editing keys (3.19.0, `crate::editing` for the text
//! operations): find and replace, line operations, Tab and Shift+Tab,
//! Enter keeping the indent, bullets and boxes, Format JSON, monospace and
//! soft wrap, copying the line, the caret's place in the footer, the
//! Editing keys sheet (`Ctrl+/`) and Open in Kludge or the user's editor
//! (`crate::outside`).
//!
//! An editing key changes the body before the `TextEdit` is drawn. One is
//! handled per frame, at the front of the frame's events: the events
//! before it are left to the `TextEdit` this frame and it (with the rest)
//! held for the next (`Editing::held`), so fast typing (or synthesized
//! input) lands in order with the caret where the key left it.

use super::*;
use crate::editing::{self, Marker, Sel};
use crate::outside;

/// The find bar (`Ctrl+f`; `Ctrl+h` with Replace).
#[derive(Default)]
pub(super) struct Find {
    pub(super) query: String,
    pub(super) with: String,
    pub(super) replace: bool,
    /// The match gone to last (the body's selection collapses while the
    /// bar has the keyboard, so next and previous go from here).
    cur: Option<Sel>,
}

/// What the editor keeps beside the label and the body.
#[derive(Default)]
pub(super) struct Editing {
    pub(super) find: Option<Find>,
    /// The body's selection as of the last frame.
    pub(super) sel: Sel,
    /// Put the body's selection here before it is drawn, and scroll to it.
    goto: Option<Sel>,
    /// Events held for the next frame (module docs).
    held: Vec<egui::Event>,
    /// The Editing keys sheet shows in place of the body.
    pub(super) keys: bool,
    /// The note's monospace flag (`Note::mono`).
    pub(super) mono: bool,
    /// The notes generation the body was last compared at (an edit saved
    /// from an outside editor is shown when nothing is unsaved here).
    seen_gen: u64,
}

/// An editing key (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ed {
    Newline,
    Indent,
    Outdent,
    Duplicate,
    DeleteLines,
    Move {
        up: bool,
    },
    Json,
    Mark(Marker),
    /// The copy key (and macOS's Control+c): the selection, or the line.
    Copy,
    /// macOS's Control+x and Control+v (Command's reach egui as events).
    Cut,
    Paste,
}

fn ed_key(e: &egui::Event) -> Option<Ed> {
    let mac = cfg!(target_os = "macos");
    match e {
        egui::Event::Copy => Some(Ed::Copy),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers: m,
            ..
        } => {
            let lead = m.ctrl || m.command || m.mac_cmd;
            let ctrl_only = mac && m.ctrl && !m.mac_cmd && !m.shift && !m.alt;
            match key {
                Key::Enter if !lead && !m.alt => Some(Ed::Newline),
                Key::Tab if !lead && !m.alt => Some(if m.shift { Ed::Outdent } else { Ed::Indent }),
                Key::D if lead && !m.shift && !m.alt => Some(Ed::Duplicate),
                Key::K if lead && m.shift && !m.alt => Some(Ed::DeleteLines),
                Key::F if lead && m.shift && !m.alt => Some(Ed::Json),
                Key::L if lead && m.shift && !m.alt => Some(Ed::Mark(Marker::Bullet)),
                Key::X if lead && m.shift && !m.alt => Some(Ed::Mark(Marker::Checkbox)),
                Key::ArrowUp | Key::ArrowDown if m.alt && !lead && !m.shift => Some(Ed::Move {
                    up: *key == Key::ArrowUp,
                }),
                Key::C if ctrl_only => Some(Ed::Copy),
                Key::X if ctrl_only => Some(Ed::Cut),
                Key::V if ctrl_only => Some(Ed::Paste),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Take a press of `Ctrl+<k>` (`Cmd` too on macOS), with Shift exactly as
/// `shift` says and no Alt.
pub(super) fn lead_key(ctx: &egui::Context, k: Key, shift: bool) -> bool {
    ctx.input_mut(|i| {
        let at = i.events.iter().position(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, modifiers: m, .. }
                if *key == k
                    && (m.ctrl || m.command || m.mac_cmd)
                    && m.shift == shift
                    && !m.alt)
        });
        at.map(|a| i.events.remove(a)).is_some()
    })
}

/// The body's selection as its `TextEdit` keeps it.
fn load_sel(ctx: &egui::Context, id: egui::Id) -> Option<Sel> {
    let r = egui::text_edit::TextEditState::load(ctx, id)?
        .cursor
        .char_range()?;
    Some(Sel::new(r.secondary.index.0, r.primary.index.0))
}

fn store_sel(ctx: &egui::Context, id: egui::Id, sel: Sel) {
    let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
        egui::text::CCursor::new(sel.anchor),
        egui::text::CCursor::new(sel.head),
    )));
    st.store(ctx, id);
}

/// What the Editing keys sheet (`Ctrl+/`) lists: the keys spelled out.
pub(super) fn keys_sheet() -> String {
    let m = MOD_LABEL;
    format!(
        "\
Editing keys (Esc or {m}/ closes this)

  {m}f  find            Enter or {m}g next, Shift+Enter or {m}Shift+g previous
  {m}h  replace         Enter replaces one, Alt+Enter replaces all
  {m}d  duplicate the line (or the lines selected)
  {m}Shift+k  delete the line      Alt+Up / Alt+Down  move the line
  Tab / Shift+Tab  indent / outdent the line (or the lines selected)
  Enter  a new line with the same indent
  {m}Shift+l  a - bullet           {m}Shift+x  a - [ ] box (again: ticks it)
  {m}Shift+f  format JSON (the selection, or the whole note)
  {m}c  copy (nothing selected: the line)   {m}x cut   {m}v paste
  {m}z  undo        {m}Shift+z  redo         {m}a  select all
  {m}Shift+m  monospace (this note)       {m}Shift+w  wrap long lines
  {m}Shift+e  open in Kludge, or in $VISUAL / $EDITOR (saves come back)
  {m}l  the label      {m}Enter  save and close      Esc  save and back
  {m}Shift+h  tuck the panel away (Ctrl+Shift+h again from any app, or the toggle
            hotkey, brings it back as it was)"
    )
}

impl Find {
    /// The match gone to, in chars (the tests read it).
    #[cfg(test)]
    pub(super) fn cur_range(&self) -> Option<std::ops::Range<usize>> {
        self.cur.map(|c| c.start()..c.end())
    }
}

impl Editing {
    /// A selection is on its way to the body (the caret is not moved to
    /// the end when it gets the keyboard back).
    pub(super) fn going(&self) -> bool {
        self.goto.is_some()
    }
}

impl PluckApp {
    /// Events held from the last frame go back in front of this frame's.
    /// On macOS, Control+z, Control+Shift+z, Control+y and Control+a are
    /// made Command's, which egui's undo, redo and select all answer (the
    /// user's leader is Control).
    pub(super) fn note_requeue(&mut self, ctx: &egui::Context) {
        if cfg!(target_os = "macos") {
            ctx.input_mut(|i| {
                for e in &mut i.events {
                    if let egui::Event::Key {
                        key: Key::Z | Key::Y | Key::A,
                        modifiers: m,
                        ..
                    } = e
                        && m.ctrl
                        && !m.mac_cmd
                        && !m.alt
                    {
                        m.ctrl = false;
                        m.mac_cmd = true;
                        m.command = true;
                    }
                }
            });
        }
        if self.note.ed.held.is_empty() {
            return;
        }
        let mut held = std::mem::take(&mut self.note.ed.held);
        ctx.input_mut(|i| {
            held.append(&mut i.events);
            i.events = held;
        });
    }

    /// Esc in the editor: the keys sheet, then the find bar, close first.
    /// False: nothing was open (Esc saves and goes back).
    pub(super) fn note_escape(&mut self) -> bool {
        if self.note.ed.keys {
            self.note.ed.keys = false;
            return true;
        }
        if let Some(f) = self.note.ed.find.take() {
            self.note.focus = Some(NoteField::Body);
            // The match gone to stays selected (else the caret stays).
            self.note.ed.goto = f.cur.or(Some(self.note.ed.sel));
            return true;
        }
        false
    }

    /// The editor's chords that work from any field: find, replace, next,
    /// previous, monospace, wrap, open outside, the keys sheet, the label.
    pub(super) fn note_chords(&mut self, ctx: &egui::Context) {
        // Exact: Ctrl+f must not take Ctrl+Shift+f (Format JSON), nor
        // Ctrl+l Ctrl+Shift+l (a bullet).
        let chord = |k: Key, shift: bool| lead_key(ctx, k, shift);
        if chord(Key::Slash, false) {
            self.note.ed.keys = !self.note.ed.keys;
        }
        if chord(Key::M, true) {
            self.note_toggle_mono();
        }
        if chord(Key::W, true) {
            let on = !self.cfg.note_wrap;
            self.cfg.note_wrap = on;
            config::try_update(|c| c.note_wrap = on);
            self.say(if on { "wrap on" } else { "wrap off" });
        }
        if chord(Key::E, true) {
            self.note_open_outside(ctx);
        }
        if chord(Key::G, true) {
            self.note_find_step(false);
        }
        if chord(Key::G, false) {
            self.note_find_step(true);
        }
        if chord(Key::F, false) {
            self.note_open_find(false);
        }
        if chord(Key::H, false) {
            self.note_open_find(true);
        }
        if chord(Key::L, false) {
            self.note.focus = Some(NoteField::Label);
        }
    }

    pub(super) fn say(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    fn note_toggle_mono(&mut self) {
        let on = !self.note.ed.mono;
        self.note.ed.mono = on;
        if let View::Note { id: Some(id), .. } = self.view {
            notes::set_mono(id, on);
        }
        self.say(if on { "monospace on" } else { "monospace off" });
    }

    /// Open the find bar (with Replace): what is selected on one line is
    /// what it looks for.
    fn note_open_find(&mut self, replace: bool) {
        let sel = self.note.ed.sel;
        let picked = (!sel.is_empty())
            .then(|| {
                let s = editing::byte_at(&self.note.body, sel.start());
                let e = editing::byte_at(&self.note.body, sel.end());
                self.note.body[s..e].to_string()
            })
            .filter(|t| !t.contains('\n'));
        let f = self.note.ed.find.get_or_insert_with(Find::default);
        if let Some(t) = picked {
            f.query = t;
            f.cur = Some(sel);
        }
        f.replace |= replace;
        self.note.focus = Some(if replace && !f.query.is_empty() {
            NoteField::With
        } else {
            NoteField::Find
        });
        self.note.ed.keys = false;
    }

    /// Where next and previous go from: the match gone to while the bar
    /// has the keyboard, else the body's selection.
    fn find_from(&self) -> Sel {
        let in_bar = matches!(self.note.field, NoteField::Find | NoteField::With);
        match self.note.ed.find.as_ref().and_then(|f| f.cur) {
            Some(c) if in_bar => c,
            _ => self.note.ed.sel,
        }
    }

    fn note_find_step(&mut self, forward: bool) {
        let from = self.find_from();
        let Some(f) = self.note.ed.find.as_mut() else {
            return;
        };
        let ms = editing::find_all(&self.note.body, &f.query);
        if let Some(i) = editing::step(&ms, from, forward) {
            let s = Sel::new(ms[i].start, ms[i].end);
            f.cur = Some(s);
            self.note.ed.goto = Some(s);
        }
    }

    fn note_replace(&mut self, all: bool) {
        let from = self.find_from();
        let Some(f) = self.note.ed.find.as_mut() else {
            return;
        };
        if f.query.is_empty() {
            return;
        }
        if all {
            let (t, s, n) = editing::replace_all(&self.note.body, from, &f.query, &f.with);
            f.cur = None;
            if n > 0 {
                self.note.body = t;
                self.note.changed_at = Some(Instant::now());
                self.note.ed.goto = Some(s);
            }
            self.say(match n {
                0 => "nothing to replace".to_string(),
                1 => "replaced 1".to_string(),
                n => format!("replaced {n}"),
            });
        } else {
            let (t, s) = editing::replace_one(&self.note.body, from, &f.query, &f.with);
            if t != self.note.body {
                self.note.body = t;
                self.note.changed_at = Some(Instant::now());
            }
            let on = !editing::find_all(&self.note.body, &f.query).is_empty();
            f.cur = on.then_some(s);
            self.note.ed.goto = Some(s);
        }
    }

    /// The find bar's own keys: Enter next (Shift+Enter previous) in Find,
    /// replace (Alt+Enter all) in Replace; Tab between the two.
    pub(super) fn note_find_keys(&mut self, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let replace = self.note.ed.find.as_ref().is_some_and(|f| f.replace);
        if consume(Modifiers::SHIFT, Key::Tab) || consume(Modifiers::NONE, Key::Tab) {
            if replace {
                self.note.focus = Some(match self.note.field {
                    NoteField::Find => NoteField::With,
                    _ => NoteField::Find,
                });
            }
            return;
        }
        if self.note.field == NoteField::With {
            if consume(Modifiers::ALT, Key::Enter) {
                self.note_replace(true);
            } else if consume(Modifiers::NONE, Key::Enter) {
                self.note_replace(false);
            }
        } else if consume(Modifiers::SHIFT, Key::Enter) {
            self.note_find_step(false);
        } else if consume(Modifiers::NONE, Key::Enter) {
            self.note_find_step(true);
        }
    }

    /// The body's editing keys (module docs).
    pub(super) fn note_body_keys(&mut self, ctx: &egui::Context) {
        let held = &mut self.note.ed.held;
        let ev = ctx.input_mut(|i| {
            let k = i.events.iter().position(|e| ed_key(e).is_some())?;
            if k > 0 {
                *held = i.events.drain(k..).collect();
                return None;
            }
            let ev = i.events.remove(0);
            if let Some(j) = i.events.iter().position(|e| ed_key(e).is_some()) {
                *held = i.events.drain(j..).collect();
            }
            Some(ev)
        });
        if !self.note.ed.held.is_empty() {
            ctx.request_repaint();
        }
        let Some(op) = ev.as_ref().and_then(ed_key) else {
            return;
        };
        let id = note_field_id(NoteField::Body);
        let n = self.note.body.chars().count();
        let sel = load_sel(ctx, id).unwrap_or(Sel::caret(n)).clamp_to(n);
        let body = self.note.body.as_str();
        let slice = |s: Sel| {
            body[editing::byte_at(body, s.start())..editing::byte_at(body, s.end())].to_string()
        };
        let done: Option<(String, Sel)> = match op {
            Ed::Newline => Some(editing::newline(body, sel)),
            Ed::Indent => Some(editing::indent(body, sel)),
            Ed::Outdent => Some(editing::outdent(body, sel)),
            Ed::Duplicate => Some(editing::duplicate(body, sel)),
            Ed::DeleteLines => Some(editing::delete_lines(body, sel)),
            Ed::Move { up } => Some(editing::move_lines(body, sel, up)),
            Ed::Mark(m) => Some(editing::toggle_marker(body, sel, m)),
            Ed::Json => {
                let r = editing::format_json(body, sel);
                self.status = Some((
                    if r.is_some() {
                        "formatted JSON"
                    } else {
                        "not JSON"
                    }
                    .into(),
                    Instant::now(),
                ));
                r
            }
            Ed::Copy => {
                let line = sel.is_empty();
                ctx.copy_text(if line {
                    editing::line_text(body, sel)
                } else {
                    slice(sel)
                });
                if line {
                    self.status = Some(("copied the line".into(), Instant::now()));
                }
                None
            }
            Ed::Cut => {
                if sel.is_empty() {
                    ctx.copy_text(editing::line_text(body, sel));
                    Some(editing::delete_lines(body, sel))
                } else {
                    ctx.copy_text(slice(sel));
                    Some(editing::replace_range(body, sel, ""))
                }
            }
            Ed::Paste => paste::read_text().map(|t| editing::replace_range(body, sel, &t)),
        };
        if let Some((text, new)) = done {
            if text != self.note.body {
                self.note.body = text;
                self.note.changed_at = Some(Instant::now());
            }
            self.note.ed.goto = Some(new);
        }
    }

    /// A save from an outside editor (`crate::outside`) shows here when
    /// nothing typed here is waiting to be saved.
    pub(super) fn note_reload(&mut self) {
        let g = notes::generation();
        if g == self.note.ed.seen_gen {
            return;
        }
        self.note.ed.seen_gen = g;
        if self.note.changed_at.is_some() {
            return;
        }
        if let View::Note { id: Some(id), .. } = self.view
            && let Some(n) = notes::get(id)
            && n.text != self.note.body
        {
            self.note.body = n.text;
            let len = self.note.body.chars().count();
            self.note.ed.goto = Some(self.note.ed.sel.clamp_to(len));
        }
    }

    /// `Ctrl+Shift+e`: the note to Kludge (or `$VISUAL` / `$EDITOR`, or
    /// TextEdit) through a private temp file whose saves come back
    /// (`crate::outside`). It goes where Open Kludge went last, in Ply
    /// (`ply::preselect`; without a window open, a new session). Once it
    /// is open there the panel hides (3.22.1: before, losing the focus to
    /// that window hid it); when it could not open, the panel stays with
    /// why.
    fn note_open_outside(&mut self, ctx: &egui::Context) {
        self.commit_note();
        let target = match self.view {
            View::Note { id: Some(id), .. } => outside::Target::Note(id),
            _ => outside::Target::New(self.note.label.clone()),
        };
        let body = self.note.body.clone();
        let ext = if crate::sources::http::json::pretty(&body).is_some() {
            "json"
        } else {
            "txt"
        };
        let file = match outside::dir().and_then(|d| outside::write_private(&d, "note", ext, &body))
        {
            Ok(f) => f,
            Err(e) => {
                say!("outside edit: {e}");
                self.say(format!("could not write the temp file: {e}"));
                return;
            }
        };
        let editor = self
            .registry
            .kludge
            .as_ref()
            .map_or(outside::Editor::Env, |k| {
                outside::Editor::Kludge(k.bin().to_path_buf())
            });
        let label = editor.label();
        let kept = self.cfg.run_places.get("kludge:").cloned();
        let wake = self.waker(ctx);
        let said = self.outside_said.clone();
        say!("outside edit: {label}");
        self.say(format!("{label}…"));
        self.handoff = true;
        std::thread::spawn(move || {
            let msg = open_outside(&editor, &file, kept.as_deref(), target, body, wake.clone());
            if let Ok(mut s) = said.lock() {
                *s = Some(msg);
            }
            wake();
        });
    }

    /// The rows band in the editor: the find bar, then the body (or the
    /// Editing keys sheet).
    pub(super) fn draw_note_body(&mut self, ui: &mut Ui, pal: &Palette) {
        let rect = ui.max_rect().shrink2(egui::vec2(PAD, 6.0));
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            if self.note.ed.keys {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt("pluck-note-keys")
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(keys_sheet())
                                    .font(FontId::monospace(11.5))
                                    .color(pal.fg),
                            )
                            .wrap(),
                        );
                    });
                return;
            }
            if self.note.ed.find.is_some() {
                self.draw_find_bar(ui, pal);
                ui.add_space(4.0);
            }
            let ctx = ui.ctx().clone();
            let id = note_field_id(NoteField::Body);
            let goto = self.note.ed.goto.take();
            if let Some(s) = goto {
                let n = self.note.body.chars().count();
                store_sel(&ctx, id, s.clamp_to(n));
            }
            let wrap = self.cfg.note_wrap;
            let font = if self.note.ed.mono {
                FontId::monospace(12.5)
            } else {
                FontId::proportional(13.0)
            };
            let query = self
                .note
                .ed
                .find
                .as_ref()
                .map(|f| f.query.clone())
                .unwrap_or_default();
            let cur = self.note.ed.find.as_ref().and_then(|f| f.cur);
            let (fg, hit, here) = (
                pal.fg,
                pal.accent.gamma_multiply(0.28),
                pal.accent.gamma_multiply(0.6),
            );
            let lfont = font.clone();
            let mut layouter = move |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                let text = buf.as_str();
                let mut job = highlight_job(text, &query, cur, &lfont, fg, hit, here);
                job.wrap.max_width = if wrap { width } else { f32::INFINITY };
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let avail = ui.available_size();
            let area = if wrap {
                egui::ScrollArea::vertical()
            } else {
                egui::ScrollArea::both()
            };
            area.auto_shrink([false, false])
                .stick_to_bottom(false)
                .id_salt("pluck-note-body")
                .show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut self.note.body)
                        .id(id)
                        .hint_text(RichText::new("Write the note…").color(pal.dim))
                        .text_color(pal.fg)
                        .font(font)
                        .frame(egui::Frame::NONE)
                        .lock_focus(true)
                        .desired_width(if wrap { f32::INFINITY } else { avail.x })
                        .min_size(avail)
                        .layouter(&mut layouter);
                    let out = edit.show(ui);
                    if out.response.changed() {
                        self.note.changed_at = Some(Instant::now());
                    }
                    if out.response.has_focus() {
                        self.note.field = NoteField::Body;
                    }
                    if let Some(r) = out.cursor_range {
                        self.note.ed.sel = Sel::new(r.secondary.index.0, r.primary.index.0);
                        if goto.is_some() {
                            let at = out
                                .galley
                                .pos_from_cursor(r.primary)
                                .translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(at.expand(12.0), Some(Align::Center));
                        }
                    }
                });
        });
    }

    /// `Find [   ] 3 of 7`, and with Replace `Replace [   ]` below.
    fn draw_find_bar(&mut self, ui: &mut Ui, pal: &Palette) {
        let count = {
            let f = self.note.ed.find.as_ref();
            let q = f.map_or("", |f| f.query.as_str());
            let ms = editing::find_all(&self.note.body, q);
            let from = self.find_from();
            match (q.is_empty(), ms.len(), editing::current(&ms, from)) {
                (true, _, _) => String::new(),
                (_, 0, _) => "no matches".to_string(),
                (_, n, Some(i)) => format!("{} of {n}", i + 1),
                (_, 1, None) => "1 match".to_string(),
                (_, n, None) => format!("{n} matches"),
            }
        };
        let Some(f) = self.note.ed.find.as_mut() else {
            return;
        };
        let field = |ui: &mut Ui, label: &str, text: &mut String, which: NoteField| {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [52.0, 18.0],
                    egui::Label::new(RichText::new(label).size(11.0).color(pal.dim)),
                );
                let r = ui.add(
                    egui::TextEdit::singleline(text)
                        .id(note_field_id(which))
                        .font(FontId::proportional(12.5))
                        .text_color(pal.fg)
                        .desired_width(220.0)
                        .lock_focus(true),
                );
                (r.changed(), r.has_focus())
            })
            .inner
        };
        let (changed, focused) = field(ui, "Find", &mut f.query, NoteField::Find);
        if focused {
            self.note.field = NoteField::Find;
        }
        if changed {
            // From where the caret is: the first match at or after it.
            f.cur = None;
        }
        if f.replace {
            let (_, focused) = field(ui, "Replace", &mut f.with, NoteField::With);
            if focused {
                self.note.field = NoteField::With;
            }
        }
        if !count.is_empty() {
            ui.label(RichText::new(count).size(11.0).color(pal.dim));
        }
        if changed {
            self.note_find_step(true);
        }
    }

    /// The footer in the editor: its keys on the left, the caret's place
    /// on the right (in the body).
    pub(super) fn note_footer_text(&self) -> String {
        let m = MOD_LABEL;
        let close = match self.view {
            View::Note {
                from: NoteFrom::Hotkey,
                ..
            } => "Esc save and close",
            _ => "Esc save and back",
        };
        if self.note.ed.keys {
            // 3.51.0: the tail says `Ctrl+/ close`.
            return "Esc close the keys".to_string();
        }
        match self.note.field {
            NoteField::Label => format!("Enter body   {m}Enter save   {close}"),
            NoteField::Body => {
                format!("{m}/ editing keys   {m}f find   {m}Enter save   {close}")
            }
            NoteField::Find => {
                "Enter next   Shift+Enter previous   Tab replace   Esc close find".to_string()
            }
            NoteField::With => {
                "Enter replace   Alt+Enter replace all   Tab find   Esc close find".to_string()
            }
        }
    }

    /// The footer's right side in the body: `Ln 3, Col 7 · 12 lines`.
    pub(super) fn note_place(&self) -> Option<String> {
        (self.note.field == NoteField::Body && !self.note.ed.keys)
            .then(|| editing::status(&self.note.body, self.note.ed.sel).text())
    }
}

/// The body as a layout job: every match of `query` on a faint
/// background, the one gone to (`cur`) stronger.
fn highlight_job(
    text: &str,
    query: &str,
    cur: Option<Sel>,
    font: &FontId,
    fg: Color32,
    hit: Color32,
    here: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let plain = egui::TextFormat::simple(font.clone(), fg);
    let mut at = 0;
    for m in editing::find_all(text, query) {
        let (s, e) = (
            editing::byte_at(text, m.start),
            editing::byte_at(text, m.end),
        );
        job.append(&text[at..s], 0.0, plain.clone());
        let on = cur.is_some_and(|c| c.start() == m.start && c.end() == m.end);
        let mut f = plain.clone();
        f.background = if on { here } else { hit };
        job.append(&text[s..e], 0.0, f);
        at = e;
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// Hand `file` to an editor (on a thread): a Ply pane where Open Kludge
/// went last (`kept`), else TextEdit; then watch it. What the footer says,
/// and whether the editor opened.
fn open_outside(
    editor: &outside::Editor,
    file: &std::path::Path,
    kept: Option<&str>,
    target: outside::Target,
    wrote: String,
    wake: sources::Waker,
) -> (String, bool) {
    use crate::sources::cli::{Bin, Runner};
    let label = editor.label();
    let ply = terminal::Installed::detect()
        .ply
        .map(|p| Arc::new(Bin(p)) as Arc<dyn Runner>);
    let runs = ply
        .as_deref()
        .and_then(|r| crate::ply::ask_version(r, "note").filter(|v| *v >= crate::ply::RUNS));
    let (Some(r), Some(v)) = (ply.as_deref(), runs) else {
        // No Ply to run an editor in: TextEdit.
        return match outside::open_text_edit(file) {
            Ok(exited) => {
                outside::watch(file.to_path_buf(), target, wrote, Some(exited), wake);
                (
                    "opened in TextEdit (no Ply): saves come back here".into(),
                    true,
                )
            }
            Err(e) => {
                outside::remove(file);
                (e, false)
            }
        };
    };
    let listed = match crate::ply::list_noted(r, "note", Some(v)) {
        Ok(l) => l,
        Err(e) => {
            outside::remove(file);
            return (e, false);
        }
    };
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    let choices = crate::ply::choices_for(
        listed.split_at,
        &listed.sessions,
        None,
        "pluck",
        false,
        home.as_deref(),
        crate::ply::now(),
    );
    let i = crate::ply::preselect(&choices, kept);
    let Some(place) = choices.get(i).map(|c| c.place.clone()) else {
        outside::remove(file);
        return ("no Ply session to open it in".into(), false);
    };
    let job = crate::ply::Job {
        place,
        cwd: home.unwrap_or_else(|| "/".into()),
        title: "pluck note".into(),
        keep: false,
        argv: outside::pane_argv(editor, file),
        path: None,
    };
    match crate::ply::start_noted(r, "note", &job) {
        Ok(w) => {
            outside::watch(file.to_path_buf(), target, wrote, None, wake);
            let said = format!(
                "{label}: Ply {} · tab {}{}; saves come back here",
                w.started.session,
                w.started.tab + 1,
                w.aside()
            );
            (said, true)
        }
        Err(e) => {
            outside::remove(file);
            (format!("Ply: {e}"), false)
        }
    }
}
