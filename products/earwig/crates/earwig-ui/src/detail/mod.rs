//! A Traffic row's details as panes, the way the browser's developer
//! tools show a request: Headers, Payload, Preview, Response, Timing, and
//! Profile, where the app's processes spent the call's time
//! ([`DetailTab`]). `h` / `l` move between them, a click on one shows it,
//! and the pane stays chosen as the selection moves between rows.
//!
//! What a row's panes show is built once for the open row ([`Built`],
//! bounded; see [`build`]; the Profile pane's [`profile::CallBuilt`] only
//! while that pane is shown) and let go when the row closes, another row
//! opens, or the row itself is let go by the table ([`FlowDetail::release`]).
//! Nothing is kept for rows that are not open.

pub mod build;
pub mod json;
pub mod profile;

use std::collections::HashSet;

use earwig_core::Flow;
use egui::{RichText, Ui};

pub use build::{Body, BodyPart, Built, DetailTab, Section};

use crate::theme::Tone;

/// Which tree a fold belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Which {
    Payload,
    Preview,
}

/// The detail panes' state: the pane chosen, and what the open row's
/// panes hold.
#[derive(Debug, Default)]
pub struct FlowDetail {
    pub tab: DetailTab,
    built: Option<Built>,
    /// Tree values folded or unfolded against their default (open for
    /// the first two levels), by tree and value. Let go with `built`.
    toggled: HashSet<(Which, usize)>,
    /// `view source`: the query string, form or JSON as sent.
    source_query: bool,
    source_body: bool,
    /// The Profile pane of the open row, while it is shown.
    call: Option<profile::CallBuilt>,
    /// What the reader opened or folded in it, and whether "how to read
    /// this" is hidden (the window remembers that).
    pub call_view: profile::CallView,
    /// An outbound call opened from a call's Profile pane: the call to
    /// come back to (`gb`), and its list (`go` opens the next).
    pub jump: Option<Jump>,
}

/// An outbound call opened from a call's Profile pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    /// The call it was opened from, and how that row reads (`GET /work`).
    pub from: u64,
    pub from_label: String,
    /// The call's outbound flows, in the pane's order (at most
    /// [`earwig_core::profile::callpath::MAX_OUTBOUND`] per process,
    /// twelve processes).
    pub list: Vec<u64>,
    /// The one open now.
    pub at: usize,
}

/// Values at these depths start unfolded.
const OPEN_DEPTH: usize = 2;
const ROW_H: f32 = 18.0;

impl FlowDetail {
    /// The row whose panes are built (`None`: nothing is held).
    pub fn holds(&self) -> Option<u64> {
        self.built
            .as_ref()
            .map(|b| b.id)
            .or(self.call.as_ref().map(|c| c.id))
    }

    /// Let go of what the open row's panes hold (the row closed).
    pub fn release(&mut self) {
        self.built = None;
        self.call = None;
        self.toggled = HashSet::new();
        self.call_view.for_row(0);
    }

    /// The open row's Profile pane, when it is built (keys act on it).
    pub fn call_built(&self) -> Option<&profile::CallBuilt> {
        self.call.as_ref()
    }

    /// The Profile pane for `f`, built if it is not, or is stale. Returns
    /// it, and the profiles whose per-sample times it read.
    pub fn call(&mut self, f: &Flow, cx: &profile::CallContext) -> &mut profile::CallBuilt {
        if !self.call.as_ref().is_some_and(|c| c.fresh(f, cx)) {
            self.call = Some(profile::CallBuilt::new(f, cx));
        }
        self.call.as_mut().expect("built above")
    }

    /// The panes for `f`, built if they are not, or are for another row
    /// or an older state of this one.
    pub fn built(&mut self, f: &Flow) -> &Built {
        let fresh = self
            .built
            .as_ref()
            .is_some_and(|b| b.id == f.id && b.stamp == build::stamp(f));
        if !fresh {
            if self.holds() != Some(f.id) {
                self.toggled = HashSet::new();
                self.source_query = false;
                self.source_body = false;
            }
            self.built = Some(Built::new(f));
        }
        self.built.as_ref().expect("built above")
    }

    /// Roughly the bytes held (0 when nothing is).
    pub fn weight(&self) -> usize {
        self.built.as_ref().map_or(0, Built::weight)
            + self.call.as_ref().map_or(0, profile::CallBuilt::weight)
            + self.toggled.len() * std::mem::size_of::<(Which, usize)>()
            + self.call_view.flipped_len() * 16
            + self
                .jump
                .as_ref()
                .map_or(0, |j| j.list.len() * 8 + j.from_label.len())
    }

    /// Draw the panes for `f`: the pane strip, then the chosen pane.
    /// `cx` is what the Profile pane reads (the session's profiles and
    /// processes); it returns what a click there asked for.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        f: &Flow,
        cx: &profile::CallContext,
    ) -> Option<profile::CallAsk> {
        self.built(f);
        if self.tab != DetailTab::Profile {
            // Only while the pane is shown.
            self.call = None;
        }
        ui.horizontal(|ui| {
            for t in DetailTab::ALL {
                ui.selectable_value(&mut self.tab, t, t.name())
                    .on_hover_text("h / l: the pane to the left / right");
            }
        });
        let b = self.built.take()?;
        let mut ask = None;
        if let Some(j) = &self.jump
            && j.list.get(j.at) == Some(&f.id)
        {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .link(format!("\u{23F4} back to {}", j.from_label))
                    .on_hover_text("gb: the call that made this one, its This call pane")
                    .clicked()
                {
                    ask = Some(profile::CallAsk::Back);
                }
                ui.label(
                    RichText::new(format!(
                        "outbound call {} of {} it made (go: the next)",
                        j.at + 1,
                        j.list.len()
                    ))
                    .weak(),
                );
            });
        }
        for n in &b.notes {
            ui.label(RichText::new(n).color(Tone::Warn.of(ui)));
        }
        ui.separator();
        let id = ui.id().with(("earwig-detail", self.tab, b.id));
        match self.tab {
            DetailTab::Headers => scroll(ui, id, |ui| headers_pane(ui, &b)),
            DetailTab::Payload => {
                let mut sq = self.source_query;
                let mut sb = self.source_body;
                scroll(ui, id, |ui| {
                    section(ui, &b.query, Some((&mut sq, &b.query_source)));
                    ui.add_space(6.0);
                    body_part(
                        ui,
                        &b.request_body,
                        Some(&mut sb),
                        Which::Payload,
                        &mut self.toggled,
                    );
                });
                self.source_query = sq;
                self.source_body = sb;
            }
            DetailTab::Preview => scroll(ui, id, |ui| {
                body_part(ui, &b.preview, None, Which::Preview, &mut self.toggled)
            }),
            DetailTab::Response => scroll(ui, id, |ui| {
                body_part(ui, &b.response, None, Which::Preview, &mut self.toggled)
            }),
            DetailTab::Timing => scroll(ui, id, |ui| timing_pane(ui, &b)),
            DetailTab::Profile => {
                self.call(f, cx);
                let view = &mut self.call_view;
                if let Some(c) = self.call.as_mut() {
                    scroll(ui, id, |ui| {
                        if let Some(a) = profile::show(ui, c, cx, view) {
                            ask = Some(a);
                        }
                    });
                }
            }
        }
        self.built = Some(b);
        ask
    }

    /// The profiles the open Profile pane read (to keep their per-sample
    /// times from the day-unused sweep).
    pub fn call_reads(&self) -> &[u64] {
        self.call.as_ref().map_or(&[], |c| &c.read)
    }
}

fn scroll(ui: &mut Ui, id: egui::Id, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .max_height(ui.available_height().max(40.0))
        .show(ui, add);
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong());
}

/// A two-column table: names, then values that wrap and can be selected.
fn pairs(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, rows: &[(String, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 2.0])
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(k).monospace().color(Tone::Purple.of(ui)));
                ui.add(
                    egui::Label::new(RichText::new(v).monospace())
                        .wrap()
                        .selectable(true),
                );
                ui.end_row();
            }
        });
}

/// A table with its title, notes, and (when given) a `view source`
/// switch with the text as sent.
fn section(ui: &mut Ui, s: &Section, source: Option<(&mut bool, &str)>) {
    let mut as_sent = None;
    ui.horizontal(|ui| {
        heading(ui, &s.title);
        if let Some((on, text)) = source
            && !text.is_empty()
        {
            let label = if *on { "view parsed" } else { "view source" };
            if ui.small_button(label).clicked() {
                *on = !*on;
            }
            if *on {
                as_sent = Some(text.to_string());
            }
        }
    });
    for n in &s.notes {
        note(ui, n);
    }
    match as_sent {
        Some(t) => text_block(ui, &t),
        None => pairs(ui, ("earwig-detail-section", &s.title), &s.rows),
    }
}

fn headers_pane(ui: &mut Ui, b: &Built) {
    heading(ui, "General");
    pairs(ui, "earwig-detail-general", &b.general);
    for s in b.header_sections() {
        ui.add_space(8.0);
        section(ui, s, None);
    }
    if let Some(a) = &b.aws {
        ui.add_space(8.0);
        heading(ui, "AWS call");
        ui.add(egui::Label::new(RichText::new(a).monospace()).selectable(true));
    }
}

fn timing_pane(ui: &mut Ui, b: &Built) {
    egui::Grid::new("earwig-detail-timing")
        .num_columns(3)
        .striped(true)
        .spacing([16.0, 2.0])
        .show(ui, |ui| {
            for (k, v, what) in &b.timing {
                ui.label(RichText::new(k).monospace().color(Tone::Purple.of(ui)));
                ui.label(RichText::new(v).monospace().strong());
                ui.label(RichText::new(what).weak());
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    for n in &b.timing_notes {
        note(ui, n);
    }
}

/// A body: its title, notes, then the text, the form or the tree.
fn body_part(
    ui: &mut Ui,
    p: &BodyPart,
    source: Option<&mut bool>,
    which: Which,
    toggled: &mut HashSet<(Which, usize)>,
) {
    let has_source = matches!(p.body, Body::Json { .. } | Body::Form { .. });
    let mut show_source = false;
    ui.horizontal(|ui| {
        heading(ui, &p.title);
        if let Some(on) = source
            && has_source
        {
            let label = if *on { "view parsed" } else { "view source" };
            if ui.small_button(label).clicked() {
                *on = !*on;
            }
            show_source = *on;
        }
    });
    for n in &p.notes {
        note(ui, n);
    }
    match &p.body {
        Body::Missing => {}
        Body::Text(t) => text_block(ui, t),
        Body::Form { source, .. } | Body::Json { source, .. } if show_source => {
            text_block(ui, source)
        }
        Body::Form { rows, .. } => pairs(ui, ("earwig-detail-form", which), rows),
        Body::Json { tree, .. } => tree_view(ui, tree, which, toggled),
    }
}

fn text_block(ui: &mut Ui, t: &str) {
    ui.add(
        egui::Label::new(RichText::new(t).monospace())
            .wrap()
            .selectable(true),
    );
}

/// Whether tree value `i` (at `depth`) is unfolded.
fn is_open(toggled: &HashSet<(Which, usize)>, which: Which, i: usize, depth: usize) -> bool {
    (depth < OPEN_DEPTH) != toggled.contains(&(which, i))
}

/// The values of `tree` shown with its folds: indices in reading order.
pub(crate) fn visible(tree: &json::Tree, open: impl Fn(usize, usize) -> bool) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tree.nodes.len() {
        out.push(i);
        let n = &tree.nodes[i];
        let container = matches!(n.val, json::Val::Object(_) | json::Val::Array(_));
        i = if container && !open(i, n.depth) {
            n.end
        } else {
            i + 1
        };
    }
    out
}

/// A JSON tree, one value a line: a container folds and unfolds with a
/// click on its arrow.
fn tree_view(ui: &mut Ui, tree: &json::Tree, which: Which, toggled: &mut HashSet<(Which, usize)>) {
    let rows = visible(tree, |i, d| is_open(toggled, which, i, d));
    let mut flip = None;
    for &i in &rows {
        let n = &tree.nodes[i];
        ui.horizontal(|ui| {
            ui.set_min_height(ROW_H);
            ui.add_space(n.depth as f32 * 14.0);
            let container = matches!(n.val, json::Val::Object(_) | json::Val::Array(_));
            if container {
                let open = is_open(toggled, which, i, n.depth);
                let arrow = if open { "\u{23F7}" } else { "\u{23F5}" };
                if ui
                    .add(egui::Button::new(RichText::new(arrow).monospace()).frame(false))
                    .on_hover_text(if open { "fold" } else { "unfold" })
                    .clicked()
                {
                    flip = Some(i);
                }
            } else {
                ui.add_space(14.0);
            }
            match &n.key {
                json::Key::Name(k) => {
                    ui.label(
                        RichText::new(format!("{k}:"))
                            .monospace()
                            .color(Tone::Purple.of(ui)),
                    );
                }
                json::Key::Index(k) => {
                    ui.label(RichText::new(format!("{k}:")).monospace().weak());
                }
                json::Key::Root => {}
            }
            let v = json::value_text(n);
            let tone = match &n.val {
                json::Val::Str(_) => Some(Tone::Teal),
                json::Val::Lit(_) => Some(Tone::Info),
                _ => None,
            };
            let mut rt = RichText::new(v).monospace();
            match tone {
                Some(t) => rt = rt.color(t.of(ui)),
                None => rt = rt.weak(),
            }
            ui.add(egui::Label::new(rt).truncate().selectable(true));
        });
    }
    if tree.capped {
        note(
            ui,
            &format!(
                "The tree stops at {} values; Response has the whole text.",
                json::MAX_NODES
            ),
        );
    }
    if let Some(i) = flip
        && !toggled.remove(&(which, i))
    {
        toggled.insert((which, i));
    }
}

#[cfg(test)]
mod tests;
