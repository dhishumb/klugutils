//! The Help view (`Ctrl+/`; plan `docs/plans/help-across-products.md` at
//! the klugutils root): Pluck's keys in the one layout every klugutils
//! product shows, built from `keys::KEYS` and the hotkeys Settings sets,
//! drawn over whatever view was showing.
//!
//! 3.51.0, the drill-down every product follows (Kludge's `?`;
//! `klug_help::HelpNav`): "finding keybind for something we have developed
//! has been a royal pain ... the idea is to drill down from topic" (the
//! user). It opens on **Here: <the view you were in>**; the topics are
//! listed with their counts (a column on the left, or one line above the
//! keys when the panel is narrow); Left / Right and Tab / Shift+Tab switch
//! topic (wrapping), Up / Down move; typing in the search field filters
//! across every topic, each hit naming its topic; `Esc` clears what was
//! typed, then closes it, as `Ctrl+/` does. The view under it keeps all
//! its state, its search included.
//!
//! The note editor keeps `Ctrl+/` for its own editing keys sheet; its keys
//! are in this help too.

use super::*;
use klug_help::{Escape, Help, HelpNav, Hint};

use crate::keys::topic;

/// The Help view's state while it shows.
pub(super) struct HelpOpen {
    /// What is typed in the search field: the filter (`nav.filter`
    /// follows it).
    pub(super) query: String,
    /// The topic and the row (`klug_help::HelpNav`).
    pub(super) nav: HelpNav,
    /// Give the field the keyboard on the next frame.
    focus: bool,
    /// Bring the highlighted row into view on the next frame.
    reveal: bool,
    /// How many rows a page is, from the last frame.
    page: usize,
}

/// The search field's id while the help shows.
fn field_id() -> egui::Id {
    egui::Id::new("pluck-help-filter")
}

/// The widest the key column gets.
const KEY_COL_MAX: f32 = 200.0;
/// From this width on the topics are a column on the left; narrower, one
/// line above the keys.
pub(super) const TOPIC_COLUMN_MIN: f32 = 520.0;
/// The topic column's width.
const TOPIC_COL: f32 = 190.0;

/// `Ctrl+/` (`Cmd+/` too on macOS; with Shift, for a layout whose `/`
/// takes it). Taken from the input when pressed.
pub(super) fn help_key(ctx: &egui::Context) -> bool {
    editor::lead_key(ctx, Key::Slash, false) || editor::lead_key(ctx, Key::Slash, true)
}

impl PluckApp {
    /// The help's topics for the view showing, its own first (the help's
    /// Here), then the others its keys come from (a source's levels, its
    /// details): what the footer's keys are checked against.
    pub(super) fn help_topics(&self) -> Vec<&'static str> {
        if self.in_note() {
            return vec![topic::NOTE_EDITOR];
        }
        if self.in_form() {
            return vec![topic::CURL_FORM];
        }
        if self.edit_open() {
            return vec![topic::EDIT_SEND, topic::DETAIL];
        }
        // The source's own topic, for its details and its levels.
        let own = |s: SourceId| -> &'static str {
            match s {
                SourceId::Clipboard => topic::CLIPBOARD,
                SourceId::Notes => topic::NOTES,
                SourceId::Passwords => topic::PASSWORDS,
                SourceId::Processes => topic::PROCESSES,
                SourceId::Tatami => topic::WINDOWS,
                SourceId::Containers => topic::CONTAINERS,
                SourceId::Kludge | SourceId::Http => topic::KLUDGE,
                SourceId::Issei => topic::ISSEI,
                SourceId::Artifactory => topic::ARTIFACTORY,
                SourceId::Browser => topic::BROWSER,
                SourceId::Repos => topic::REPOS,
                SourceId::Folders => topic::FOLDERS,
                SourceId::Apps => topic::APPS,
                SourceId::Keys => topic::KEYS,
                SourceId::Menu => topic::MENU,
            }
        };
        if let Some(d) = &self.detail {
            let first = if self.json_view().is_some() || self.code_view().is_some() {
                topic::JSON
            } else {
                topic::DETAIL
            };
            return vec![first, topic::DETAIL, topic::JSON, own(d.source)];
        }
        match self.mode {
            Mode::KeyName | Mode::KeyValue => {
                let mut v = vec![topic::LEVELS];
                v.extend(self.open_source().map(own));
                return v;
            }
            Mode::WorkspaceName => return vec![topic::WINDOWS],
            Mode::RepoSave => return vec![topic::REPOS],
            Mode::GitText => return vec![topic::FOLDERS],
            Mode::Rename { .. } | Mode::SaveSecret { .. } | Mode::Search => {}
        }
        match self.open_source() {
            None => vec![topic::MAIN],
            Some(s @ (SourceId::Kludge | SourceId::Http | SourceId::Issei)) => {
                vec![own(s), topic::LEVELS]
            }
            Some(s @ SourceId::Artifactory) => vec![own(s), topic::LEVELS],
            Some(s) => vec![own(s)],
        }
    }

    /// The topic the help opens on: the view's own.
    pub(super) fn help_here(&self) -> &'static str {
        self.help_topics()[0]
    }

    /// Open the Help view over the view showing, on Here.
    pub(super) fn open_help(&mut self) {
        let here = self.help_here();
        say!("panel: help ({here})");
        self.help = Some(HelpOpen {
            query: String::new(),
            nav: HelpNav::new(Some(here)),
            focus: true,
            reveal: true,
            page: 10,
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

    /// Every key of Pluck, the help's rows.
    pub(super) fn help_all(&self) -> Help {
        keys::help(&self.cfg)
    }

    /// The help's rows that match what is typed (all of them, nothing
    /// typed).
    pub(super) fn help_shown(&self) -> Help {
        let all = self.help_all();
        match &self.help {
            Some(h) => all.filter(&h.query),
            None => all,
        }
    }

    /// The Help view's keys: `Ctrl+/` closes it, `Esc` clears what was
    /// typed and then closes it, Left / Right and Tab / Shift+Tab switch
    /// topic, Up, Down, Page Up, Page Down, Home and End move. Typed text
    /// goes to the field (drawn by `draw_help_header`).
    pub(super) fn handle_help_keys(&mut self, ctx: &egui::Context) {
        if help_key(ctx) {
            self.close_help();
            return;
        }
        let help = self.help_all();
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let Some(h) = self.help.as_mut() else {
            return;
        };
        h.nav.filter = h.query.clone();
        if consume(Modifiers::NONE, Key::Escape) {
            match h.nav.clear_or_close() {
                Escape::Cleared => {
                    h.query.clear();
                    h.reveal = true;
                }
                Escape::Closed => self.close_help(),
            }
            return;
        }
        // Nothing to open here.
        consume(Modifiers::NONE, Key::Enter);
        let mut moved = true;
        if consume(Modifiers::NONE, Key::ArrowLeft) || consume(Modifiers::SHIFT, Key::Tab) {
            h.nav.prev_topic(&help);
            h.query.clear();
        } else if consume(Modifiers::NONE, Key::ArrowRight) || consume(Modifiers::NONE, Key::Tab) {
            h.nav.next_topic(&help);
            h.query.clear();
        } else if consume(Modifiers::NONE, Key::ArrowDown) {
            h.nav.down(&help, 1);
        } else if consume(Modifiers::NONE, Key::ArrowUp) {
            h.nav.up(1);
        } else if consume(Modifiers::NONE, Key::PageDown) {
            h.nav.page_down(&help, h.page);
        } else if consume(Modifiers::NONE, Key::PageUp) {
            h.nav.page_up(h.page);
        } else if consume(Modifiers::NONE, Key::Home) {
            h.nav.first();
        } else if consume(Modifiers::NONE, Key::End) {
            h.nav.last(&help);
        } else {
            moved = false;
        }
        h.reveal |= moved;
    }

    /// The footer's keys while the help shows (the tail is `Ctrl+/
    /// close`, `help_tail`).
    pub(super) fn help_footer_text(&self) -> String {
        match &self.help {
            Some(h) if !h.query.trim().is_empty() => {
                let n = self.help_shown().rows().len();
                let rows = if n == 1 { "key matches" } else { "keys match" };
                format!("{n} {rows}   Esc clear   Up/Down move")
            }
            _ => "Left/Right topic   Up/Down move   type to filter   Esc close".to_string(),
        }
    }

    /// The footer's tail: `Ctrl+/ keys`, or `Ctrl+/ close` where `Ctrl+/`
    /// closes what shows (this help, the note editor's keys sheet).
    pub(super) fn help_tail(&self) -> Hint {
        let closes = self.help.is_some() || (self.in_note() && self.note.ed.keys);
        if closes {
            Hint::new(keys::HELP.keys[0], "close")
        } else {
            keys::HELP.entry()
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
            .hint_text(RichText::new("Help: type to filter every topic").color(pal.dim))
            .text_color(pal.fg)
            .font(FontId::proportional(15.0))
            .frame(egui::Frame::NONE)
            .lock_focus(true)
            .desired_width(ui.available_width());
        let resp = ui.add(edit);
        if h.query != before {
            h.nav.filter = h.query.clone();
            h.nav.row = 0;
            h.reveal = true;
        }
        if h.focus || ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
            h.focus = false;
        }
    }

    /// The topics (a column, or one line when narrow) and the keys of the
    /// one chosen, or every topic's hits while something is typed.
    pub(super) fn draw_help(&mut self, ui: &mut Ui, pal: &Palette) {
        let help = self.help_all();
        let Some(h) = self.help.as_mut() else {
            return;
        };
        h.nav.filter = h.query.clone();
        let v = h.nav.visible(&help);
        let filtering = h.nav.filtering();
        let full = ui.max_rect();
        let wide = full.width() >= TOPIC_COLUMN_MIN;
        let (topics_at, rows_at) = if wide {
            let split = full.left() + TOPIC_COL;
            (
                Rect::from_min_max(full.min, egui::pos2(split, full.bottom())),
                Rect::from_min_max(egui::pos2(split + 1.0, full.top()), full.max),
            )
        } else {
            let line = full.top() + ROW_HEIGHT;
            (
                Rect::from_min_max(full.min, egui::pos2(full.right(), line)),
                Rect::from_min_max(egui::pos2(full.left(), line), full.max),
            )
        };
        let mut pick: Option<usize> = None;
        ui.scope_builder(UiBuilder::new().max_rect(topics_at), |ui| {
            if wide {
                pick = topic_column(ui, pal, &v.topics, v.topic, filtering);
            } else {
                topic_strip(ui, pal, &v.topics, v.topic, filtering, v.rows.len());
            }
        });
        if wide {
            ui.painter().vline(
                topics_at.right() + 0.5,
                topics_at.y_range(),
                Stroke::new(1.0, pal.border),
            );
        } else {
            ui.painter().hline(
                topics_at.x_range(),
                topics_at.bottom() - 0.5,
                Stroke::new(1.0, pal.border),
            );
        }
        let key_font = FontId::monospace(12.0);
        let col = v
            .rows
            .iter()
            .map(|r| {
                ui.fonts_mut(|f| f.layout_no_wrap(r.row.keys.clone(), key_font.clone(), pal.fg))
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
            .min(KEY_COL_MAX);
        let reveal = std::mem::take(&mut h.reveal);
        let mut clicked: Option<usize> = None;
        ui.scope_builder(UiBuilder::new().max_rect(rows_at), |ui| {
            let out = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt(("pluck-help", v.topic, filtering))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(4.0);
                    if v.rows.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(PAD);
                            ui.label(RichText::new("No keys match.").color(pal.dim));
                        });
                    }
                    for (i, hit) in v.rows.iter().enumerate() {
                        let selected = i == v.row;
                        let r = ui.horizontal_top(|ui| {
                            ui.add_space(PAD);
                            let k = ui.add(
                                egui::Label::new(
                                    RichText::new(&hit.row.keys)
                                        .font(key_font.clone())
                                        .color(pal.accent),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                            ui.add_space((col - k.rect.width()).max(0.0) + 10.0);
                            let mut what = RichText::new(&hit.row.what).size(12.5).color(pal.fg);
                            if selected {
                                what = what.strong();
                            }
                            ui.add(egui::Label::new(what).wrap());
                            if filtering {
                                ui.add_space(8.0);
                                ui.label(RichText::new(&hit.topic).size(11.0).color(pal.dim));
                            }
                        });
                        let rect = r.response.rect.expand2(egui::vec2(0.0, 2.0));
                        if selected {
                            ui.painter().rect_filled(
                                Rect::from_min_max(
                                    egui::pos2(rows_at.left() + 4.0, rect.top()),
                                    egui::pos2(rows_at.right() - 4.0, rect.bottom()),
                                ),
                                4.0,
                                pal.accent.gamma_multiply(0.12),
                            );
                            if reveal {
                                ui.scroll_to_rect(rect, None);
                            }
                        }
                        if ui
                            .interact(rect, ui.id().with(("help-row", i)), Sense::click())
                            .clicked()
                        {
                            clicked = Some(i);
                        }
                        ui.add_space(4.0);
                    }
                    ui.add_space(6.0);
                });
            let per = (out.inner_rect.height() / (ROW_HEIGHT - 6.0)).floor() as usize;
            h.page = per.max(1);
        });
        if let Some(i) = pick {
            h.nav.topic = i;
            h.nav.row = 0;
            h.nav.filter.clear();
            h.query.clear();
            h.reveal = true;
        }
        if let Some(i) = clicked {
            h.nav.row = i;
        }
    }
}

/// The topics as a column: each title and its count (its hits, while a
/// filter is typed: a topic with none is dim), the chosen one marked.
/// Returns the topic clicked.
fn topic_column(
    ui: &mut Ui,
    pal: &Palette,
    topics: &[klug_help::Topic],
    chosen: Option<usize>,
    filtering: bool,
) -> Option<usize> {
    let mut pick = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .id_salt("pluck-help-topics")
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(4.0);
            for (i, t) in topics.iter().enumerate() {
                let on = chosen == Some(i);
                let colour = if filtering && t.count == 0 {
                    pal.dim
                } else if on {
                    pal.accent
                } else {
                    pal.fg
                };
                let r = ui.horizontal(|ui| {
                    ui.set_min_height(19.0);
                    ui.add_space(PAD);
                    let mut title = RichText::new(&t.title).size(12.5).color(colour);
                    if on || t.here {
                        title = title.strong();
                    }
                    ui.add(egui::Label::new(title).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(t.count.to_string()).size(11.0).color(pal.dim));
                    });
                });
                if on {
                    ui.painter().rect_filled(
                        r.response.rect.shrink2(egui::vec2(4.0, 0.0)),
                        4.0,
                        pal.accent.gamma_multiply(0.12),
                    );
                }
                let hit = ui.interact(
                    r.response.rect,
                    ui.id().with(("help-topic", i)),
                    Sense::click(),
                );
                if hit.clicked() {
                    pick = Some(i);
                }
            }
        });
    pick
}

/// The topics as one line (a narrow panel): `< Here: Clipboard  12 >
/// 1/24`, or while a filter is typed, how many keys of how many topics
/// match.
fn topic_strip(
    ui: &mut Ui,
    pal: &Palette,
    topics: &[klug_help::Topic],
    chosen: Option<usize>,
    filtering: bool,
    hits: usize,
) {
    let text = match chosen {
        Some(i) if !filtering => {
            let t = &topics[i];
            format!("‹ {}  {} ›   {}/{}", t.title, t.count, i + 1, topics.len())
        }
        _ => {
            let n = topics.iter().filter(|t| t.count > 0 && !t.here).count();
            format!("{hits} keys in {n} topics")
        }
    };
    ui.horizontal_centered(|ui| {
        ui.add_space(PAD);
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(pal.accent)).truncate());
    });
}

#[cfg(test)]
mod tests;
