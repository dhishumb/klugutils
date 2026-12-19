//! Folding sections for a side panel's secondary tools ("Run a command",
//! "Open an exported session", the shell proxy): one compact row with a
//! title and a one-line description, plus a coloured status line that
//! shows folded or not.

use egui::{Response, RichText, Sense, TextStyle, Ui, WidgetInfo, WidgetType, pos2, vec2};

use crate::theme::Tone;

/// A section's header.
#[derive(Clone, Debug)]
pub struct SideSection<'a> {
    /// Also the header's accessible name.
    pub title: &'a str,
    /// One line on what it is for (cut short when narrow).
    pub description: &'a str,
    /// A state to show even while folded ("on · 127.0.0.1:51511").
    pub status: Option<(Tone, String)>,
}

/// Draw a section's header; a click on it should toggle `open`.
pub fn side_section(ui: &mut Ui, s: &SideSection<'_>, open: bool) -> Response {
    let body = ui.text_style_height(&TextStyle::Body);
    let small = ui.text_style_height(&TextStyle::Small);
    let line = body + 6.0;
    let h = line + if s.status.is_some() { small + 4.0 } else { 0.0 };
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let title = s.title.to_string();
    resp.widget_info(|| WidgetInfo::selected(WidgetType::CollapsingHeader, true, open, &title));
    let v = ui.visuals().clone();
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let cy = rect.top() + line / 2.0;
    let tri = pos2(rect.left() + 10.0, cy);
    let t = 4.0;
    let pts = if open {
        vec![
            tri + vec2(-t, -t * 0.6),
            tri + vec2(t, -t * 0.6),
            tri + vec2(0.0, t * 0.8),
        ]
    } else {
        vec![
            tri + vec2(-t * 0.6, -t),
            tri + vec2(-t * 0.6, t),
            tri + vec2(t * 0.8, 0.0),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        pts,
        v.weak_text_color(),
        egui::Stroke::NONE,
    ));
    let x = rect.left() + 20.0;
    let lay = |text: RichText, width: f32| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            width.max(1.0),
            TextStyle::Body,
        )
    };
    let tg = lay(
        RichText::new(s.title).color(v.text_color()),
        rect.right() - x - 4.0,
    );
    let tw = tg.size().x;
    ui.painter()
        .galley(pos2(x, cy - tg.size().y / 2.0), tg, v.text_color());
    let room = rect.right() - x - tw - 12.0;
    if room > 40.0 {
        let dg = lay(
            RichText::new(s.description)
                .small()
                .color(v.weak_text_color()),
            room,
        );
        ui.painter().galley(
            pos2(x + tw + 8.0, cy - dg.size().y / 2.0 + 1.0),
            dg,
            v.weak_text_color(),
        );
    }
    if let Some((tone, text)) = &s.status {
        let y = rect.top() + line + small / 2.0;
        let c = tone.color(&v);
        ui.painter().circle_filled(pos2(x + 4.0, y), 3.5, c);
        let sg = lay(
            RichText::new(text).small().color(c),
            rect.right() - x - 16.0,
        );
        ui.painter()
            .galley(pos2(x + 12.0, y - sg.size().y / 2.0), sg, c);
    }
    resp
}
