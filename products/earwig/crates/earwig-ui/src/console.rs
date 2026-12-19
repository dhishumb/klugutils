//! The Logs tab as a console: the program's output line by line, newest
//! at the bottom (followed), level badges, access-log lines as requests
//! (method, path, status), and a raw view of the lines as printed.

use std::collections::VecDeque;

use earwig_core::LogRecord;
use earwig_core::table::clock;
use egui::{RichText, TextEdit, Ui};

use crate::badge::{badge, level_tone, method_tone, status_tone};
use crate::theme::Tone;

/// Lines kept.
const KEEP: usize = 50_000;
const ROW_H: f32 = 18.0;

pub struct ConsoleView {
    lines: VecDeque<LogRecord>,
    /// Keep the newest line in view.
    pub follow: bool,
    /// Show lines exactly as printed.
    pub raw: bool,
    search: String,
    /// Index of the oldest line still shown after a Clear.
    cleared: usize,
    total: usize,
}

impl Default for ConsoleView {
    fn default() -> Self {
        ConsoleView {
            lines: VecDeque::new(),
            follow: true,
            raw: false,
            search: String::new(),
            cleared: 0,
            total: 0,
        }
    }
}

impl ConsoleView {
    pub fn push(&mut self, l: LogRecord) {
        if self.lines.len() >= KEEP {
            self.lines.pop_front();
            self.cleared = self.cleared.saturating_sub(1);
        }
        self.lines.push_back(l);
        self.total += 1;
    }

    pub fn len(&self) -> usize {
        self.lines.len() - self.cleared.min(self.lines.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn matches(&self, l: &LogRecord) -> bool {
        if self.search.is_empty() {
            return true;
        }
        let q = self.search.to_lowercase();
        q.split_whitespace()
            .all(|t| l.raw.to_lowercase().contains(t) || l.message.to_lowercase().contains(t))
    }

    /// Toolbar and lines. `extra` adds buttons to the toolbar (Table view
    /// switch, unified log).
    pub fn show(&mut self, ui: &mut Ui, extra: impl FnOnce(&mut Ui)) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Search");
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .hint_text("all terms")
                    .desired_width((ui.available_width() * 0.3).clamp(120.0, 220.0)),
            );
            ui.checkbox(&mut self.follow, "Follow")
                .on_hover_text("keep the newest line in view");
            ui.checkbox(&mut self.raw, "Raw")
                .on_hover_text("the lines exactly as the program printed them");
            if ui
                .add_enabled(!self.is_empty(), egui::Button::new("Clear"))
                .on_hover_text("hide the lines there are now")
                .clicked()
            {
                self.cleared = self.lines.len();
            }
            if self.cleared > 0 && ui.button("Show cleared").clicked() {
                self.cleared = 0;
            }
            extra(ui);
            ui.label(RichText::new(format!("{} lines", self.len())).weak());
        });
        ui.separator();
        let shown: Vec<usize> = (self.cleared.min(self.lines.len())..self.lines.len())
            .filter(|&i| self.matches(&self.lines[i]))
            .collect();
        if shown.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(if self.lines.is_empty() {
                        "No output yet."
                    } else {
                        "No lines match."
                    })
                    .weak(),
                );
            });
            return;
        }
        let raw = self.raw;
        egui::ScrollArea::both()
            .id_salt("console")
            .auto_shrink([false, false])
            .stick_to_bottom(self.follow)
            .show_rows(ui, ROW_H, shown.len(), |ui, range| {
                for &i in &shown[range] {
                    let l = &self.lines[i];
                    ui.horizontal(|ui| {
                        ui.set_height(ROW_H);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if raw {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(crate::table::one_line(&l.raw)).monospace(),
                                )
                                .extend()
                                .selectable(true),
                            );
                            return;
                        }
                        ui.label(RichText::new(clock(l.ts_ms)).weak().monospace());
                        if matches!(l.source, earwig_core::LogSource::Stderr) {
                            ui.label(RichText::new("err").small().color(Tone::Muted.of(ui)))
                                .on_hover_text("written to stderr");
                        }
                        if let Some(tone) = level_tone(l.level) {
                            badge(ui, l.level.as_str(), tone, false);
                        }
                        match &l.access {
                            Some(a) => {
                                badge(ui, &a.method, method_tone(&a.method), false);
                                ui.add(
                                    egui::Label::new(RichText::new(&a.path).monospace())
                                        .selectable(true),
                                );
                                if let Some(st) = a.status {
                                    badge(
                                        ui,
                                        &st.to_string(),
                                        status_tone(st).unwrap_or(Tone::Muted),
                                        false,
                                    );
                                }
                                let mut tail = Vec::new();
                                if let Some(us) = a.duration_us {
                                    tail.push(format!("{:.1} ms", us as f64 / 1000.0));
                                }
                                if let Some(b) = a.bytes {
                                    tail.push(earwig_core::table::human_bytes(b));
                                }
                                if let Some(c) = &a.client {
                                    tail.push(format!("from {c}"));
                                }
                                if !tail.is_empty() {
                                    ui.label(RichText::new(tail.join(" · ")).weak());
                                }
                            }
                            None => {
                                let mut rt =
                                    RichText::new(crate::table::one_line(&l.message)).monospace();
                                if l.level >= earwig_core::Level::Error {
                                    rt = rt.color(Tone::Bad.of(ui));
                                } else if l.level == earwig_core::Level::Warn {
                                    rt = rt.color(Tone::Warn.of(ui));
                                }
                                ui.add(egui::Label::new(rt).extend().selectable(true));
                            }
                        }
                    });
                }
            });
    }
}
