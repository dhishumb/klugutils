//! What gets which colour, and the small coloured pieces drawn with it:
//! badges (a tinted pill with coloured text) and status dots.
//!
//! The mapping is restrained on purpose: status and level keep their
//! good/warn/bad meaning; methods, directions, kinds of service and
//! runtimes get accent hues that carry no judgement.

use earwig_core::{Direction, Level, RuntimeKind, Service, ServiceCategory};
use egui::{Color32, Response, RichText, Sense, Ui, Vec2};

use crate::theme::Tone;

/// An HTTP method's colour: reads stay blue, writes green, updates
/// amber/teal, deletes red, the rest purple.
pub fn method_tone(method: &str) -> Tone {
    match method {
        "GET" => Tone::Info,
        "POST" => Tone::Good,
        "PUT" => Tone::Warn,
        "PATCH" => Tone::Teal,
        "DELETE" => Tone::Bad,
        _ => Tone::Purple,
    }
}

/// An HTTP status class's colour.
pub fn status_tone(status: u16) -> Option<Tone> {
    match status {
        100..=199 => Some(Tone::Muted),
        200..=299 => Some(Tone::Good),
        300..=399 => Some(Tone::Info),
        400..=499 => Some(Tone::Warn),
        500..=599 => Some(Tone::Bad),
        _ => None,
    }
}

/// A log level's colour (`None`: unknown level, plain text).
pub fn level_tone(level: Level) -> Option<Tone> {
    match level {
        Level::Fatal | Level::Error => Some(Tone::Bad),
        Level::Warn => Some(Tone::Warn),
        Level::Info | Level::Notice => Some(Tone::Good),
        Level::Debug | Level::Trace => Some(Tone::Muted),
        Level::Unknown => None,
    }
}

/// Incoming teal, outgoing purple.
pub fn direction_tone(d: Direction) -> Tone {
    match d {
        Direction::Inbound => Tone::Teal,
        Direction::Outbound => Tone::Purple,
    }
}

/// A kind of service's accent: AWS amber (as before; its databases
/// purple), other clouds blue, databases purple, caches pink, queues and
/// search teal, the rest muted.
pub fn service_tone(s: &Service) -> Option<Tone> {
    let name = s.name.to_ascii_lowercase();
    Some(match s.category {
        ServiceCategory::Aws
            if [
                "dynamo",
                "rds",
                "aurora",
                "documentdb",
                "keyspaces",
                "neptune",
            ]
            .iter()
            .any(|d| name.contains(d)) =>
        {
            Tone::Purple
        }
        ServiceCategory::Aws => Tone::Warn,
        ServiceCategory::Cloud => Tone::Info,
        ServiceCategory::Database => Tone::Purple,
        ServiceCategory::Cache => Tone::Pink,
        ServiceCategory::Queue | ServiceCategory::Search => Tone::Teal,
        _ => Tone::Muted,
    })
}

/// A runtime's accent: its badge in the listener list and in the
/// Overview header.
pub fn runtime_tone(kind: RuntimeKind) -> Tone {
    match kind {
        RuntimeKind::Python | RuntimeKind::Perl => Tone::Info,
        RuntimeKind::Node => Tone::Good,
        RuntimeKind::Rust => Tone::Warn,
        RuntimeKind::Go | RuntimeKind::Deno => Tone::Teal,
        RuntimeKind::Java | RuntimeKind::Erlang => Tone::Bad,
        RuntimeKind::Ruby => Tone::Pink,
        RuntimeKind::Bun | RuntimeKind::Php | RuntimeKind::Dotnet => Tone::Purple,
        _ => Tone::Muted,
    }
}

/// A small pill: `text` in the tone's colour on a faint tint of it.
/// `selected`: drawn on a selected (highlighted) row.
pub fn badge(ui: &mut Ui, text: &str, tone: Tone, selected: bool) -> Response {
    let visuals = ui.visuals().clone();
    let (fg, under) = if selected {
        (tone.color_selected(&visuals), visuals.selection.bg_fill)
    } else {
        (tone.color(&visuals), visuals.panel_fill)
    };
    egui::Frame::new()
        .fill(tone.badge_fill(&visuals, under))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).color(fg).strong())
                    .selectable(false)
                    .extend(),
            )
        })
        .response
}

/// `text` as one line whose first `n` bytes are a badge (the tone's
/// colour on a faint tint of it, bold) and the rest in `rest_tone` (or
/// the normal text colour). For table cells: one label keeps the cell's
/// text whole.
pub fn badge_job(
    ui: &Ui,
    text: &str,
    n: usize,
    tone: Tone,
    rest_tone: Option<Tone>,
    selected: bool,
) -> egui::text::LayoutJob {
    let visuals = ui.visuals();
    let mut n = n.min(text.len());
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    let (head, rest) = text.split_at(n);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (fg, under) = if selected {
        (tone.color_selected(visuals), visuals.selection.bg_fill)
    } else {
        (tone.color(visuals), visuals.panel_fill)
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        head,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: fg,
            background: tone.badge_fill(visuals, under),
            expand_bg: 2.0,
            ..Default::default()
        },
    );
    if !rest.is_empty() {
        let color = match rest_tone {
            Some(t) if selected => t.color_selected(visuals),
            Some(t) => t.color(visuals),
            None if selected => visuals.strong_text_color(),
            None => visuals.text_color(),
        };
        job.append(
            rest,
            0.0,
            egui::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            },
        );
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(f32::INFINITY);
    job
}

/// A filled circle (drawn, not a glyph: it shows in every font).
pub fn dot(ui: &mut Ui, tone: Tone, diameter: f32) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(diameter + 2.0), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), diameter / 2.0, tone.of(ui));
    r
}

/// A session's tab: a status dot and a selectable title.
pub fn session_tab(ui: &mut Ui, selected: bool, label: &str, tone: Tone, why: &str) -> Response {
    // One widget (the dot is a custom atom inside the button), so a
    // wrapping row of tabs wraps between tabs, never inside one.
    let id = ui.next_auto_id().with("dot");
    let out = egui::Button::selectable(selected, (egui::Atom::custom(id, Vec2::splat(8.0)), label))
        .atom_ui(ui);
    if let Some(r) = out.rect(id) {
        let c = if selected {
            tone.color_selected(ui.visuals())
        } else {
            tone.color(ui.visuals())
        };
        ui.painter().circle_filled(r.center(), 4.0, c);
    }
    out.response.on_hover_text(why)
}

/// A small line chart of `values` (oldest first) in `tone`, `size` big;
/// empty when fewer than two values.
pub fn sparkline(ui: &mut Ui, values: &[f64], tone: Tone, size: Vec2) -> Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
    if values.len() < 2 {
        return r;
    }
    let max = values.iter().copied().fold(f64::MIN, f64::max).max(1e-9);
    let min = values.iter().copied().fold(f64::MAX, f64::min);
    // From zero, unless everything sits high up (memory): then from a
    // little under the lowest value, so changes show.
    let lo = if min > max * 0.5 {
        min - (max - min).max(max * 0.02)
    } else {
        0.0
    };
    let span = (max - lo).max(1e-9);
    let n = values.len() - 1;
    let pts: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = rect.left() + rect.width() * i as f32 / n as f32;
            let y = rect.bottom()
                - 2.0
                - (rect.height() - 4.0) * ((*v - lo) / span).clamp(0.0, 1.0) as f32;
            egui::pos2(x, y)
        })
        .collect();
    let c = tone.of(ui);
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, c)));
    r
}

/// Text in a tone (for labels).
pub fn toned(ui: &Ui, text: impl Into<String>, tone: Tone) -> RichText {
    RichText::new(text.into()).color(tone.of(ui))
}

/// A faint tint of `tone` for a panel's background.
pub fn panel_tint(ui: &Ui, tone: Tone) -> Color32 {
    let v = ui.visuals();
    tone.badge_fill(v, v.panel_fill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings() {
        assert_eq!(method_tone("GET"), Tone::Info);
        assert_eq!(method_tone("DELETE"), Tone::Bad);
        assert_eq!(method_tone("OPTIONS"), Tone::Purple);
        assert_eq!(status_tone(201), Some(Tone::Good));
        assert_eq!(status_tone(404), Some(Tone::Warn));
        assert_eq!(status_tone(503), Some(Tone::Bad));
        assert_eq!(status_tone(0), None);
        assert_eq!(direction_tone(Direction::Inbound), Tone::Teal);
        assert_eq!(runtime_tone(RuntimeKind::Python), Tone::Info);
        assert_eq!(level_tone(Level::Error), Some(Tone::Bad));
    }
}
