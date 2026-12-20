//! The two buttons at the right end of the window's top strip: Settings
//! (a gear) and Help (`?`). No menu bar, in the window or native (the
//! owner's choice of 2026-12-19); every other action is a key, a `:`
//! command, or a button where its subject is. Each tooltip names its key.

use egui::{Response, RichText, Sense, Stroke, Ui, vec2};

/// What a strip button asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopAction {
    Settings,
    Help,
}

/// The Settings button's accessible name and tooltip.
pub const SETTINGS_TIP: &str = if cfg!(target_os = "macos") {
    "Settings (⌘,)"
} else {
    "Settings (ctrl+,)"
};
/// The Help button's tooltip.
pub const HELP_TIP: &str = "Help: keys, commands, what earwig can see (?)";

/// A gear drawn with the painter (no font has to hold one): eight teeth
/// round a ring.
fn gear(ui: &mut Ui) -> Response {
    let h = ui.spacing().interact_size.y;
    let (rect, resp) = ui.allocate_exact_size(vec2(h, h), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), SETTINGS_TIP)
    });
    let v = ui.style().interact(&resp);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let c = rect.center();
    let r = h * 0.28;
    let color = v.fg_stroke.color;
    let p = ui.painter();
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let dir = vec2(a.cos(), a.sin());
        p.line_segment(
            [c + dir * r, c + dir * (r + h * 0.13)],
            Stroke::new(h * 0.12, color),
        );
    }
    p.circle_stroke(c, r, Stroke::new(h * 0.1, color));
    p.circle_filled(c, h * 0.08, color);
    resp
}

/// Draw the two buttons, right to left (call inside a right-to-left
/// layout, so Help ends up last).
pub fn buttons(ui: &mut Ui) -> Option<TopAction> {
    let mut out = None;
    if ui
        .add(egui::Button::new(RichText::new("?").strong()).frame(false))
        .on_hover_text(HELP_TIP)
        .clicked()
    {
        out = Some(TopAction::Help);
    }
    if gear(ui).on_hover_text(SETTINGS_TIP).clicked() {
        out = Some(TopAction::Settings);
    }
    out
}
