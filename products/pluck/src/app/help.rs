//! The Help view (`Ctrl+/`; plan `docs/plans/help-across-products.md` at
//! the klugutils root): Pluck's keys in the one layout every klugutils
//! product shows (what you can type, the shared keys, Pluck's own by
//! view), built from `keys::KEYS` and the hotkeys Settings sets, and drawn
//! as rows in the panel over whatever view was showing. The search field
//! filters it (`klug_help::Help::filter`: every word typed must occur in a
//! row); `Esc` clears what was typed, then closes it, as `Ctrl+/` does.
//! The view under it keeps all its state, its search included.
//!
//! The note editor keeps `Ctrl+/` for its own editing keys sheet; its keys
//! are in this help too.

use super::*;
use klug_help::{Help, Line};

/// The Help view's state while it shows.
pub(super) struct HelpOpen {
    /// What is typed in the search field: the filter.
    pub(super) query: String,
    /// Give the field the keyboard on the next frame.
    focus: bool,
    /// Scroll here on the next frame.
    scroll: Option<f32>,
    /// The last frame's scroll offset, the most it can scroll, and the
    /// height of a page.
    offset: f32,
    max: f32,
    page: f32,
}

/// The search field's id while the help shows.
fn field_id() -> egui::Id {
    egui::Id::new("pluck-help-filter")
}

/// Up or Down scrolls this far.
const STEP: f32 = 40.0;
/// The widest the key column gets.
const KEY_COL_MAX: f32 = 200.0;

/// `Ctrl+/` (`Cmd+/` too on macOS; with Shift, for a layout whose `/`
/// takes it). Taken from the input when pressed.
pub(super) fn help_key(ctx: &egui::Context) -> bool {
    editor::lead_key(ctx, Key::Slash, false) || editor::lead_key(ctx, Key::Slash, true)
}

impl PluckApp {
    /// Open the Help view over the view showing.
    pub(super) fn open_help(&mut self) {
        say!("panel: help");
        self.help = Some(HelpOpen {
            query: String::new(),
            focus: true,
            scroll: Some(0.0),
            offset: 0.0,
            max: 0.0,
            page: 200.0,
        });
    }

    /// Back to the view under it, the keyboard where it was.
    pub(super) fn close_help(&mut self) {
        self.help = None;
        if self.in_form() {
            self.form_ui.focus = Some(self.form_ui.field);
        } else if self.in_edit() {
            self.edit_ui.focus = Some(self.edit_ui.field);
        } else {
            self.focus_search = true;
        }
    }

    /// The help as it shows now: Pluck's, filtered by what is typed.
    pub(super) fn help_shown(&self) -> Help {
        let all = keys::help(&self.cfg);
        match &self.help {
            Some(h) => all.filter(&h.query),
            None => all,
        }
    }

    /// The Help view's keys: `Ctrl+/` closes it, `Esc` clears what was
    /// typed and then closes it, Up, Down, Page Up and Page Down scroll.
    /// Typed text goes to the field (drawn by `draw_help_header`).
    pub(super) fn handle_help_keys(&mut self, ctx: &egui::Context) {
        if help_key(ctx) {
            self.close_help();
            return;
        }
        let consume = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let Some(h) = self.help.as_mut() else {
            return;
        };
        if consume(Key::Escape) {
            if h.query.is_empty() {
                self.close_help();
            } else {
                h.query.clear();
                h.scroll = Some(0.0);
            }
            return;
        }
        // Nothing to open here.
        consume(Key::Enter);
        let page = (h.page - 24.0).max(STEP);
        for (k, by) in [
            (Key::ArrowDown, STEP),
            (Key::ArrowUp, -STEP),
            (Key::PageDown, page),
            (Key::PageUp, -page),
        ] {
            if consume(k) {
                let from = h.scroll.unwrap_or(h.offset);
                h.scroll = Some((from + by).clamp(0.0, h.max));
            }
        }
    }

    /// The footer while the help shows.
    pub(super) fn help_footer_text(&self) -> String {
        let close = format!("{} close", keys::HELP.keys[0]);
        match &self.help {
            Some(h) if !h.query.is_empty() => {
                let n = self.help_shown().rows().len();
                let rows = if n == 1 { "row" } else { "rows" };
                format!("{n} {rows}   Esc clear   {close}")
            }
            _ => format!("type to filter   Up Down scroll   Esc or {close}"),
        }
    }

    /// The header: the search field, as the filter.
    pub(super) fn draw_help_header(&mut self, ui: &mut Ui, pal: &Palette) {
        let Some(h) = self.help.as_mut() else {
            return;
        };
        let before = h.query.clone();
        let edit = egui::TextEdit::singleline(&mut h.query)
            .id(field_id())
            .hint_text(RichText::new("Help: type to filter the keys").color(pal.dim))
            .text_color(pal.fg)
            .font(FontId::proportional(15.0))
            .frame(egui::Frame::NONE)
            .lock_focus(true)
            .desired_width(ui.available_width());
        let resp = ui.add(edit);
        if h.query != before {
            h.scroll = Some(0.0);
        }
        if h.focus || ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
            h.focus = false;
        }
    }

    /// The rows: section titles, groups, and each key with what it does,
    /// the text lined up after the widest key.
    pub(super) fn draw_help(&mut self, ui: &mut Ui, pal: &Palette) {
        let lines = self.help_shown().lines();
        let key_font = FontId::monospace(12.0);
        let indent = |nested: bool| if nested { 18.0 } else { 6.0 };
        let col = lines
            .iter()
            .filter_map(|l| match l {
                Line::Key { keys, nested, .. } => {
                    let w = ui
                        .fonts_mut(|f| f.layout_no_wrap(keys.clone(), key_font.clone(), pal.fg))
                        .size()
                        .x;
                    Some(indent(*nested) + w)
                }
                _ => None,
            })
            .fold(0.0_f32, f32::max)
            .min(KEY_COL_MAX);
        let Some(h) = self.help.as_mut() else {
            return;
        };
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("pluck-help");
        if let Some(off) = h.scroll.take() {
            area = area.vertical_scroll_offset(off);
        }
        let out = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(6.0);
            if lines.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(PAD);
                    ui.label(RichText::new("No keys match.").color(pal.dim));
                });
            }
            for l in &lines {
                match l {
                    Line::Heading(t) => {
                        ui.add_space(4.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(PAD);
                            ui.label(RichText::new(t).size(12.5).strong().color(pal.fg));
                        });
                    }
                    Line::Group(g) => {
                        ui.horizontal_top(|ui| {
                            ui.add_space(PAD + indent(false));
                            ui.label(RichText::new(g).size(12.0).color(pal.accent));
                        });
                    }
                    Line::Key { keys, what, nested } => {
                        ui.horizontal_top(|ui| {
                            let ind = indent(*nested);
                            ui.add_space(PAD + ind);
                            let r = ui.add(
                                egui::Label::new(
                                    RichText::new(keys).font(key_font.clone()).color(pal.accent),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                            let gap = (col - ind - r.rect.width()).max(0.0) + 10.0;
                            ui.add_space(gap);
                            ui.add(
                                egui::Label::new(RichText::new(what).size(12.5).color(pal.fg))
                                    .wrap(),
                            );
                        });
                    }
                }
            }
            ui.add_space(6.0);
        });
        h.offset = out.state.offset.y;
        h.max = (out.content_size.y - out.inner_rect.height()).max(0.0);
        h.page = out.inner_rect.height();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_help::Section;

    fn app() -> PluckApp {
        let mut app = PluckApp::for_test(Registry::with_tatami(None));
        app.visible = true;
        app
    }

    fn chord(k: Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }
    }

    fn plain(k: Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// One whole frame (`frame_ui`) on a `w` × `h` screen; what it
    /// painted, a line per baseline, each text at its column (7 points a
    /// character): the panel as drawn.
    fn frame(
        app: &mut PluckApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        (w, h): (f32, f32),
    ) -> Vec<String> {
        app.cfg_gen = config::generation();
        app.snap_gen = store::generation();
        app.notes_gen = notes::generation();
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        out.textures_delta.clear();
        let mut texts: Vec<(f32, f32, String)> = Vec::new();
        fn walk(s: &egui::Shape, out: &mut Vec<(f32, f32, String)>) {
            match s {
                egui::Shape::Text(t) => {
                    for row in &t.galley.rows {
                        let text = row.text();
                        if !text.trim().is_empty() {
                            out.push((t.pos.y + row.pos.y, t.pos.x + row.pos.x, text));
                        }
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        for c in &out.shapes {
            walk(&c.shape, &mut texts);
        }
        texts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut lines: Vec<(f32, Vec<(f32, String)>)> = Vec::new();
        for (y, x, t) in texts {
            match lines.last_mut() {
                Some((ly, l)) if (y - *ly).abs() < 4.0 => l.push((x, t)),
                _ => lines.push((y, vec![(x, t)])),
            }
        }
        lines
            .into_iter()
            .map(|(_, parts)| {
                let mut s = String::new();
                for (x, t) in parts {
                    let at = (x / 7.0).round() as usize;
                    let len = s.chars().count();
                    if at > len {
                        s.push_str(&" ".repeat(at - len));
                    } else if !s.is_empty() {
                        s.push(' ');
                    }
                    s.push_str(&t);
                }
                s.trim_end().to_string()
            })
            .collect()
    }

    const SCREEN: (f32, f32) = (760.0, 3600.0);

    /// `Ctrl+/` opens it over the main menu and shows the three sections
    /// in order; `Ctrl+/` closes it, the main menu as it was.
    #[test]
    fn ctrl_slash_opens_the_help_over_the_view_and_closes_it() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.query = "clip".into();
        frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
        assert!(app.help.is_some());
        let shown = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
        let h = app.help_shown();
        let at = |s: Section| shown.find(&h.title(s)).unwrap_or_else(|| panic!("{shown}"));
        assert!(at(Section::Type) < at(Section::Shared));
        assert!(at(Section::Shared) < at(Section::Product));
        assert!(shown.contains("Ctrl+,"), "{shown}");
        assert_eq!(app.query, "clip", "the view's search is kept");
        frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
        assert!(app.help.is_none());
        assert_eq!(app.query, "clip");
        // The view's rows are back (the root's search for "clip").
        let drawn = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
        assert!(!drawn.contains(&h.title(Section::Shared)), "{drawn}");
        assert!(drawn.contains("Clipboard"), "{drawn}");
    }

    /// Test 3 of the plan, through the panel: what is typed in the search
    /// field filters the rows; a second word narrows them; nonsense
    /// leaves none; Esc clears, then closes.
    #[test]
    fn typing_filters_the_help_and_esc_clears_then_closes() {
        let ctx = egui::Context::default();
        let mut app = app();
        frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
        let all = app.help_shown().rows().len();
        frame(&mut app, &ctx, vec![], SCREEN);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("copy".into())],
            SCREEN,
        );
        assert_eq!(app.help.as_ref().map(|h| h.query.as_str()), Some("copy"));
        let one = app.help_shown();
        let n1 = one.rows().len();
        assert!(n1 > 2 && n1 < all, "{n1} of {all}");
        assert!(one.rows().iter().all(|r| {
            format!("{} {} {} {}", one.title(r.section), r.group, r.keys, r.what)
                .to_lowercase()
                .contains("copy")
        }));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text(" json".into())],
            SCREEN,
        );
        let two = app.help_shown();
        let n2 = two.rows().len();
        assert!(n2 >= 1 && n2 < n1, "{n2} of {n1}");
        assert!(two.render(100).contains("Ctrl+j"), "{}", two.render(100));
        assert!(app.footer_text().starts_with(&format!("{n2} row")));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text(" zqxv".into())],
            SCREEN,
        );
        assert!(app.help_shown().is_empty());
        let drawn = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
        assert!(drawn.contains("No keys match."), "{drawn}");
        frame(&mut app, &ctx, vec![plain(Key::Escape)], SCREEN);
        assert_eq!(app.help.as_ref().map(|h| h.query.as_str()), Some(""));
        assert_eq!(app.help_shown().rows().len(), all);
        frame(&mut app, &ctx, vec![plain(Key::Escape)], SCREEN);
        assert!(app.help.is_none(), "the second Esc closes it");
        assert!(app.visible, "and not the panel");
    }

    /// The note editor keeps `Ctrl+/` for its editing keys sheet.
    #[test]
    fn the_note_editor_keeps_ctrl_slash_for_its_keys_sheet() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.enter_view(View::Note {
            id: None,
            from: NoteFrom::Hotkey,
        });
        frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
        assert!(app.help.is_none());
        assert!(app.note.ed.keys);
    }

    /// The root's footer names the help (3.47.0: and, with nothing typed,
    /// the jump keys).
    #[test]
    fn the_main_menus_footer_names_the_help() {
        let app = app();
        assert_eq!(
            app.view_footer_text(),
            "Enter open   Space jump keys   Ctrl+, settings   Ctrl+/ help   Esc"
        );
    }

    /// Test 4 of the plan: a plain-text picture of the help as the panel
    /// draws it, whole and filtered; with `KLUG_HELP_PICTURES` set, written
    /// to `$KLUG_HELP_PICTURES/pluck.txt` and `pluck-filtered.txt`.
    #[test]
    fn a_picture_of_the_help() {
        let ctx = egui::Context::default();
        let mut app = app();
        frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
        frame(&mut app, &ctx, vec![], SCREEN);
        let whole = frame(&mut app, &ctx, vec![], SCREEN).join("\n") + "\n";
        assert!(whole.contains("Shared keys (leader: Ctrl)"), "{whole}");
        assert!(whole.contains("this help (type to filter)"), "{whole}");
        assert!(whole.contains("Note editor"), "{whole}");
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("edit".into())],
            SCREEN,
        );
        frame(&mut app, &ctx, vec![], SCREEN);
        let filtered = frame(&mut app, &ctx, vec![], SCREEN).join("\n") + "\n";
        assert!(filtered.contains("Edit and send"), "{filtered}");
        assert!(!filtered.contains("Processes"), "{filtered}");
        // The same rows as the layout's own text picture.
        let text = app.help_shown().render(100);
        for keys in app.help_shown().rows().iter().map(|r| r.keys.clone()) {
            assert!(filtered.contains(&keys), "{keys} not drawn:\n{filtered}");
            assert!(text.contains(&keys));
        }
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("pluck.txt"), &whole).unwrap();
            std::fs::write(dir.join("pluck-filtered.txt"), &filtered).unwrap();
        }
    }
}
