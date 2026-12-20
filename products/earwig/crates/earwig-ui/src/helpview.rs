//! The help window: the layout every klugutils product shares
//! (`klug_help::HelpNav`): topics on the left, Here (the keys of the
//! place you are in) first, the topic's keys on the right, typing
//! filters across every topic, Esc clears the filter, then closes. Its
//! first topic, About earwig, holds the version, the user guide's link
//! and what earwig can see on this machine.

use earwig_core::Capabilities;
use egui::{Context, Event, Key, RichText, Ui};
use klug_help::{Escape, Help, HelpNav};

use crate::keys;

/// The user guide, on GitHub.
pub const GUIDE_URL: &str =
    "https://github.com/dhishumb/klugutils/blob/main/products/earwig/docs/USER_GUIDE.md";

/// The About topic's title.
pub const ABOUT: &str = "About earwig";

/// What the About topic says.
pub struct About<'a> {
    pub version: &'a str,
    pub caps: &'a Capabilities,
}

/// A key the help reads while it is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpKey {
    Char(char),
    Backspace,
    Up,
    Down,
    /// Previous topic (Left, Shift-Tab).
    Left,
    /// Next topic (Right, Tab).
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Esc,
}

/// The help's state while it is open.
#[derive(Clone, Debug)]
pub struct HelpView {
    help: Help,
    nav: HelpNav,
    /// The About topic is selected (it is not one of the help's topics).
    about: bool,
    /// When it was opened ([`keys::tick`]): Esc order.
    pub opened_at: u64,
}

impl HelpView {
    /// The help, opened on `here` (a topic of [`keys::help`]).
    pub fn new(here: Option<&str>) -> Self {
        HelpView {
            help: keys::help(),
            nav: HelpNav::new(here),
            about: false,
            opened_at: keys::tick(),
        }
    }

    /// The topic shown (`About earwig`, `Here: read a table`, ...), or
    /// `None` while a filter is typed.
    pub fn topic(&self) -> Option<String> {
        if self.nav.filtering() {
            return None;
        }
        if self.about {
            return Some(ABOUT.to_string());
        }
        let v = self.nav.visible(&self.help);
        v.topic.map(|i| v.topics[i].title.clone())
    }

    /// The titles of the topics, in order (About first).
    pub fn topic_titles(&self) -> Vec<String> {
        let mut out = vec![ABOUT.to_string()];
        out.extend(self.nav.topics(&self.help).into_iter().map(|t| t.title));
        out
    }

    /// The filter typed.
    pub fn filter(&self) -> &str {
        &self.nav.filter
    }

    /// The rows shown, as `keys  what`.
    pub fn rows(&self) -> Vec<String> {
        if self.about && !self.nav.filtering() {
            return Vec::new();
        }
        self.nav
            .visible(&self.help)
            .rows
            .iter()
            .map(|h| format!("{}  {}", h.row.keys, h.row.what))
            .collect()
    }

    /// One key; false when it closed the help.
    pub fn key(&mut self, k: HelpKey) -> bool {
        let h = &self.help;
        match k {
            HelpKey::Char(c) => {
                self.about = false;
                self.nav.type_char(c);
            }
            HelpKey::Backspace => self.nav.backspace(),
            HelpKey::Up => self.nav.up(1),
            HelpKey::Down => self.nav.down(h, 1),
            HelpKey::PageUp => self.nav.page_up(10),
            HelpKey::PageDown => self.nav.page_down(h, 10),
            HelpKey::Home => self.nav.first(),
            HelpKey::End => self.nav.last(h),
            HelpKey::Right => {
                let n = self.nav.topics(h).len();
                if self.about {
                    self.about = false;
                    self.nav.topic = 0;
                    self.nav.filter.clear();
                } else if self.nav.topic + 1 >= n {
                    self.about = true;
                    self.nav.filter.clear();
                } else {
                    self.nav.next_topic(h);
                }
            }
            HelpKey::Left => {
                let n = self.nav.topics(h).len();
                if self.about {
                    self.about = false;
                    self.nav.topic = n.saturating_sub(1);
                    self.nav.filter.clear();
                } else if self.nav.topic == 0 {
                    self.about = true;
                    self.nav.filter.clear();
                } else {
                    self.nav.prev_topic(h);
                }
            }
            HelpKey::Esc => return self.nav.clear_or_close() == Escape::Cleared,
        }
        true
    }

    /// Read this frame's keys from `ctx` (and take them, so nothing
    /// behind the help sees them). False when they closed it.
    pub fn read_keys(&mut self, ctx: &Context) -> bool {
        let keys: Vec<HelpKey> = ctx.input_mut(|i| {
            let mut out = Vec::new();
            i.events.retain(|e| {
                let k = match e {
                    Event::Text(t) => {
                        out.extend(t.chars().map(HelpKey::Char));
                        return false;
                    }
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.command && !modifiers.ctrl => match key {
                        Key::Backspace => HelpKey::Backspace,
                        Key::ArrowUp => HelpKey::Up,
                        Key::ArrowDown => HelpKey::Down,
                        Key::ArrowLeft => HelpKey::Left,
                        Key::ArrowRight => HelpKey::Right,
                        Key::Tab if modifiers.shift => HelpKey::Left,
                        Key::Tab => HelpKey::Right,
                        Key::PageUp => HelpKey::PageUp,
                        Key::PageDown => HelpKey::PageDown,
                        Key::Home => HelpKey::Home,
                        Key::End => HelpKey::End,
                        Key::Escape => HelpKey::Esc,
                        _ => return true,
                    },
                    _ => return true,
                };
                out.push(k);
                false
            });
            out
        });
        keys.into_iter().all(|k| self.key(k))
    }

    /// Draw the help window; false when its close button was pressed.
    pub fn show(&mut self, ctx: &Context, about: &About) -> bool {
        let mut open = true;
        let screen = ctx.content_rect();
        egui::Window::new("Help")
            .id(egui::Id::new("earwig-help"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([
                (screen.width() - 80.0).clamp(320.0, 820.0),
                (screen.height() - 120.0).clamp(240.0, 520.0),
            ])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| self.body(ui, about));
        open
    }

    fn body(&mut self, ui: &mut Ui, about: &About) {
        ui.horizontal_wrapped(|ui| {
            let typed = if self.nav.filter.is_empty() {
                RichText::new("type to filter").weak()
            } else {
                RichText::new(format!("filter: {}", self.nav.filter)).strong()
            };
            ui.label(typed);
            ui.label(
                RichText::new("Left/Right topics · Up/Down rows · Esc clears, then closes")
                    .weak()
                    .small(),
            );
        });
        ui.separator();
        let titles = self.topic_titles();
        let v = self.nav.visible(&self.help);
        let counts: Vec<usize> = v.topics.iter().map(|t| t.count).collect();
        let selected = if self.nav.filtering() {
            None
        } else if self.about {
            Some(0)
        } else {
            v.topic.map(|i| i + 1)
        };
        let mut clicked = None;
        let row_at = v.row;
        let rows: Vec<(String, String, String)> = v
            .rows
            .iter()
            .map(|h| (h.topic.clone(), h.row.keys.clone(), h.row.what.clone()))
            .collect();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(190.0);
                for (i, t) in titles.iter().enumerate() {
                    let label = match i {
                        0 => t.clone(),
                        _ => format!("{t} ({})", counts[i - 1]),
                    };
                    if ui.selectable_label(selected == Some(i), label).clicked() {
                        clicked = Some(i);
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("help-rows")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if selected == Some(0) {
                        // Top-down, wrapped at the pane's width (the
                        // row this sits in is laid out left to right).
                        let w = ui.available_width();
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_max_width(w);
                            about_topic(ui, about);
                        });
                        return;
                    }
                    if rows.is_empty() {
                        ui.label(RichText::new("No key matches the filter.").weak());
                    }
                    let filtering = self.nav.filtering();
                    egui::Grid::new("help-grid")
                        .num_columns(2)
                        .spacing([16.0, 4.0])
                        .striped(true)
                        .show(ui, |ui| {
                            for (i, (topic, k, what)) in rows.iter().enumerate() {
                                let mut key = RichText::new(k).monospace().strong();
                                if i == row_at {
                                    key = key.color(crate::theme::Tone::Info.of(ui));
                                }
                                ui.label(key);
                                if filtering {
                                    ui.label(format!("{what}  ({topic})"));
                                } else {
                                    ui.label(what);
                                }
                                ui.end_row();
                            }
                        });
                });
        });
        if let Some(i) = clicked {
            self.nav.filter.clear();
            if i == 0 {
                self.about = true;
            } else {
                self.about = false;
                self.nav.topic = i - 1;
                self.nav.row = 0;
            }
        }
    }
}

fn about_topic(ui: &mut Ui, about: &About) {
    ui.heading(format!("earwig {}", about.version));
    ui.label("Watches what a local program does: its network, logs, CPU and memory.");
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("User guide:");
        ui.hyperlink_to("docs/USER_GUIDE.md", GUIDE_URL);
    });
    ui.label(
        RichText::new("earwig keys prints these keys in a terminal (--json for scripts).").weak(),
    );
    ui.add_space(8.0);
    ui.strong("What earwig can see here");
    crate::views::capabilities_line(ui, about.caps);
    ui.add(
        egui::Label::new(RichText::new(crate::views::capabilities_text(about.caps)).small()).wrap(),
    );
}
