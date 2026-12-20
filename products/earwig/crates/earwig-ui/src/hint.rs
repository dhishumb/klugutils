//! The one-row key hint at the bottom of the window, drawn from
//! [`crate::keys::hint_line`]: in normal mode the keys most reached for
//! and the prefixes (`g +go`), after a prefix the keys that follow it.
//! It never wraps: what does not fit goes to further pages (`... 1/2`,
//! Tab turns them). A message (`copied the URL`) or where you are (with
//! the bars hidden) takes the left end.

use egui::text::LayoutJob;
use egui::{FontId, RichText, TextFormat, Ui};

use crate::keys;
use crate::theme::Tone;

/// How many monospace columns `width` points hold.
pub fn columns(ui: &Ui, width: f32) -> usize {
    let font = FontId::monospace(ui.text_style_height(&egui::TextStyle::Small).max(11.0));
    let w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'm')).max(1.0);
    (width / w).floor().max(0.0) as usize
}

/// Draw the row. `left`: a message or a place, with its tone, before
/// the keys. Returns how many pages the keys have.
pub fn hint_row(
    ui: &mut Ui,
    prefix: Option<char>,
    page: usize,
    left: Option<(Tone, &str)>,
) -> usize {
    let size = ui.text_style_height(&egui::TextStyle::Small).max(11.0);
    let font = FontId::monospace(size);
    let v = ui.visuals().clone();
    let mut pages = 1;
    ui.horizontal(|ui| {
        if let Some(title) = prefix.and_then(keys::prefix_title) {
            ui.label(
                RichText::new(title)
                    .font(font.clone())
                    .color(Tone::Info.of(ui)),
            );
        }
        if let Some((tone, text)) = left {
            ui.add(
                egui::Label::new(RichText::new(text).font(font.clone()).color(tone.of(ui)))
                    .truncate(),
            );
            ui.add_space(12.0);
        }
        let cols = columns(ui, ui.available_width());
        let line = keys::hint_line(prefix, cols, page);
        pages = line.pages;
        let entries = keys::hint_entries(prefix);
        let key = TextFormat::simple(font.clone(), v.strong_text_color());
        let word = TextFormat::simple(font.clone(), v.weak_text_color());
        let mut job = LayoutJob::default();
        let sep = |job: &mut LayoutJob| {
            if !job.text.is_empty() {
                job.append(klug_help::SEP, 0.0, word.clone());
            }
        };
        for &i in &line.shown {
            let h = &entries[i];
            sep(&mut job);
            job.append(&h.key, 0.0, key.clone());
            if !h.word.is_empty() {
                job.append(&format!(" {}", h.word), 0.0, word.clone());
            }
        }
        if line.pages > 1 {
            sep(&mut job);
            job.append(
                &format!("{} {}/{}", klug_help::MORE, line.page + 1, line.pages),
                0.0,
                word.clone(),
            );
        }
        // The tail at the right end.
        let tail = if prefix.is_some() {
            klug_help::Hint::new("Esc", "cancel")
        } else {
            keys::tail()
        };
        ui.add(egui::Label::new(job).selectable(false));
        if !line.tail.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut job = LayoutJob::default();
                job.append(&tail.key, 0.0, key.clone());
                job.append(&format!(" {}", tail.word), 0.0, word.clone());
                ui.add(egui::Label::new(job).selectable(false));
            });
        }
    });
    pages
}
