//! The side panel's list of listening apps.
//!
//! One card per process, grouped: your projects first (two-line cards:
//! project name and port chips, then runtime, a short label and the pid),
//! then developer tools, apps and system, folded by default with a count.
//! Identical siblings fold into one row (`claude ×4`). A click opens the
//! process's session (or shows it, when it is open already); ⌘- or
//! shift-click selects several for "Open N". The full command line, working
//! directory and executable are in each card's tooltip.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use earwig_core::table::clock_secs;
use earwig_core::{AppCategory, AppRuntime, Listener, ListenerScanner, ProjectNaming, now_ms};
use egui::{
    Color32, Galley, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, TextStyle, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

use crate::theme::{Hue, Tone};

mod model;

use model::{Card, Group, Row};

/// How long a listener that appeared while the window was open is
/// highlighted as new.
const NEW_FOR: Duration = Duration::from_secs(12);
/// Left and right padding inside a card.
const PAD: f32 = 6.0;
/// Room left of the text for the open-session dot or the select box.
const GUTTER: f32 = 16.0;

/// What the user asked the picker to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// Open (or show, when open already) a session for each of these
    /// pids.
    Open(Vec<u32>),
    /// Launch this command under earwig.
    Launch(String),
}

/// The badge colour of a runtime.
pub fn runtime_hue(r: AppRuntime) -> Hue {
    crate::badge::runtime_tone(r)
}

/// The badge text of a runtime.
fn runtime_badge(r: AppRuntime) -> &'static str {
    match r {
        AppRuntime::Native | AppRuntime::Unknown => "binary",
        AppRuntime::Dotnet => ".net",
        r => r.as_str(),
    }
}

/// The accent of a group's heading.
pub fn category_hue(c: AppCategory) -> Hue {
    match c {
        AppCategory::Project => Tone::Good,
        AppCategory::Tool => Tone::Purple,
        AppCategory::App => Tone::Teal,
        _ => Tone::Muted,
    }
}

/// The newest scan, waiting for the list to be drawn. Only the newest: a
/// list nobody draws (the side panel hidden, the window minimized for a
/// day) must not pile up a scan every two seconds.
type Latest = Arc<Mutex<Option<Result<Vec<Listener>, String>>>>;

fn publish(latest: &Latest, scan: Result<Vec<Listener>, String>) {
    *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(scan);
}

/// The listening apps, refreshed in the background. See the module docs.
pub struct ListenerPicker {
    listeners: Vec<Listener>,
    cards: Vec<Card>,
    error: Option<String>,
    latest: Latest,
    /// Wakes the background thread for an early scan.
    wake: Option<Sender<()>>,
    /// Pids selected for "Open N".
    selected: BTreeSet<u32>,
    filter: String,
    command: String,
    decrypt_https: bool,
    updated: Option<Instant>,
    collapsed: BTreeSet<AppCategory>,
    /// Sibling rows the user unfolded (by key).
    expanded: BTreeSet<String>,
    /// Pids with an open session, and its colour when the app has one.
    open: BTreeMap<u32, Option<Color32>>,
    /// Pids seen so far (`None` before the first list).
    known: Option<BTreeSet<u32>>,
    /// When each new pid appeared.
    new_since: HashMap<u32, Instant>,
    home: Option<String>,
    /// How your projects are named (folder or package name).
    naming: ProjectNaming,
}

impl ListenerPicker {
    /// Starts a thread that lists listeners every `every` (and when
    /// [`ListenerPicker::refresh`] asks) and repaints `ctx`. The thread
    /// ends when the picker is dropped.
    pub fn new(ctx: &egui::Context, every: Duration) -> Self {
        let latest = Latest::default();
        let (wake, woken) = mpsc::channel::<()>();
        let ctx = ctx.clone();
        let slot = Arc::clone(&latest);
        let _ = thread::Builder::new()
            .name("earwig-listeners".into())
            .spawn(move || {
                // Caches what each process is, so refreshes stay cheap.
                let mut scanner = ListenerScanner::new();
                loop {
                    let r = scanner.scan().map_err(|e| e.to_string());
                    publish(&slot, r);
                    ctx.request_repaint();
                    match woken.recv_timeout(every) {
                        Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
        let mut p = Self::empty(latest);
        p.wake = Some(wake);
        p
    }

    /// A picker over a fixed list, with no background thread: for tests,
    /// screenshots and demos. [`ListenerPicker::set_listeners`] replaces
    /// the list as a scan would.
    pub fn with_listeners(listeners: Vec<Listener>) -> Self {
        let mut p = Self::empty(Latest::default());
        p.set_listeners(listeners);
        p
    }

    fn empty(latest: Latest) -> Self {
        ListenerPicker {
            listeners: Vec::new(),
            cards: Vec::new(),
            error: None,
            latest,
            wake: None,
            selected: BTreeSet::new(),
            filter: String::new(),
            command: String::new(),
            decrypt_https: false,
            updated: None,
            collapsed: [AppCategory::Tool, AppCategory::App, AppCategory::System]
                .into_iter()
                .collect(),
            expanded: BTreeSet::new(),
            open: BTreeMap::new(),
            known: None,
            new_since: HashMap::new(),
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
            naming: ProjectNaming::Folder,
        }
    }

    /// How your projects are named: by folder (the default) or by the
    /// package name their manifest gives. The header's "Name by" control
    /// changes it.
    pub fn naming(&self) -> ProjectNaming {
        self.naming
    }

    pub fn set_naming(&mut self, naming: ProjectNaming) {
        if self.naming != naming {
            self.naming = naming;
            self.cards = model::cards_named(&self.listeners, self.home.as_deref(), naming);
        }
    }

    pub fn listeners(&self) -> &[Listener] {
        &self.listeners
    }

    /// Replace the list, as a background scan does: pids not seen before
    /// (after the first list) are highlighted as new for a few seconds.
    pub fn set_listeners(&mut self, listeners: Vec<Listener>) {
        let now = Instant::now();
        let pids: BTreeSet<u32> = listeners.iter().map(|l| l.pid).collect();
        if let Some(known) = &self.known {
            for p in pids.difference(known) {
                self.new_since.insert(*p, now);
            }
        }
        self.new_since
            .retain(|p, t| pids.contains(p) && t.elapsed() < NEW_FOR);
        self.selected.retain(|p| pids.contains(p));
        self.known = Some(pids);
        self.cards = model::cards_named(&listeners, self.home.as_deref(), self.naming);
        self.listeners = listeners;
        self.error = None;
        self.updated = Some(now);
    }

    /// Scan again now (the background thread's next scan comes early).
    pub fn refresh(&self) {
        if let Some(w) = &self.wake {
            let _ = w.send(());
        }
    }

    /// The pids "Open N" would open.
    pub fn selected_pids(&self) -> BTreeSet<u32> {
        self.selected.clone()
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// The filter box's text.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, f: &str) {
        self.filter = f.to_string();
    }

    /// Groups shown folded (by default all but your projects). Save it to
    /// remember it across launches.
    pub fn collapsed_groups(&self) -> Vec<AppCategory> {
        self.collapsed.iter().copied().collect()
    }

    pub fn set_collapsed_groups(&mut self, groups: impl IntoIterator<Item = AppCategory>) {
        self.collapsed = groups.into_iter().collect();
    }

    /// Tell the picker which pids have an open session (with the colour
    /// that marks its tab, when the app gives tabs colours). Their cards
    /// are marked; clicking one should show that session.
    pub fn set_open_sessions(&mut self, open: impl IntoIterator<Item = (u32, Option<Color32>)>) {
        self.open = open.into_iter().collect();
    }

    /// Whether `pid`'s card is marked as having an open session, and the
    /// colour its marker was given (`None`: the default green).
    pub fn open_marker(&self, pid: u32) -> Option<Option<Color32>> {
        self.open.get(&pid).copied()
    }

    /// The run box's "Decrypt HTTPS" option: launch the command through
    /// earwig's local HTTPS proxy (see `earwig_core::proxy`). Read it
    /// when handling [`PickerAction::Launch`].
    pub fn decrypt_https(&self) -> bool {
        self.decrypt_https
    }

    pub fn set_decrypt_https(&mut self, on: bool) {
        self.decrypt_https = on;
    }

    fn drain(&mut self) {
        let scan = self.latest.lock().unwrap_or_else(|e| e.into_inner()).take();
        match scan {
            Some(Ok(l)) => self.set_listeners(l),
            Some(Err(e)) => self.error = Some(e),
            None => {}
        }
    }

    /// Whether `pid` appeared while the list was shown (highlighted for a
    /// few seconds).
    pub fn is_new(&self, pid: u32) -> bool {
        self.new_since
            .get(&pid)
            .is_some_and(|t| t.elapsed() < NEW_FOR)
    }

    /// The list (header, filter, groups). See [`ListenerPicker::show_with`].
    pub fn show(&mut self, ui: &mut Ui) -> Option<PickerAction> {
        self.show_with(ui, |_| {})
    }

    /// The list, with `header_right` drawn at the right end of the
    /// heading's row (an app's own buttons). Fills the height it is given;
    /// the groups scroll.
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        header_right: impl FnOnce(&mut Ui),
    ) -> Option<PickerAction> {
        self.drain();
        let mut action = None;
        self.header(ui, header_right);
        self.filter_box(ui, &mut action);
        if !self.selected.is_empty() {
            self.selection_bar(ui, &mut action);
        }
        if let Some(e) = &self.error {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Could not list listeners: {e}"))
                        .color(Tone::Bad.of(ui))
                        .small(),
                )
                .wrap(),
            );
        }
        ui.add_space(2.0);
        let groups = model::groups(&self.cards, &self.filter);
        egui::ScrollArea::vertical()
            .id_salt("listeners")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                self.list(ui, &groups, &mut action);
            });
        if !self.new_since.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            self.new_since.retain(|_, t| t.elapsed() < NEW_FOR);
        }
        action
    }

    fn header(&mut self, ui: &mut Ui, right: impl FnOnce(&mut Ui)) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Listening").heading().strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
        });
        let ports = self.listeners.len();
        let procs = self.cards.len();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let summary = match self.updated {
            None => "looking\u{2026}".to_string(),
            Some(t) => format!(
                "{} on {} \u{B7} {}s ago",
                plural(procs, "app", "apps"),
                plural(ports, "port", "ports"),
                t.elapsed().as_secs()
            ),
        };
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(w, ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // Right to left: the name control, Refresh, then the
                // summary in what is left (cut short when narrow).
                let mut naming = self.naming;
                naming_control(ui, &mut naming);
                self.set_naming(naming);
                if self.wake.is_some()
                    && ui
                        .small_button("Refresh")
                        .on_hover_text("list the listening apps again now")
                        .clicked()
                {
                    self.refresh();
                }
                ui.add(egui::Label::new(RichText::new(summary).weak().small()).truncate());
            },
        );
    }

    fn filter_box(&mut self, ui: &mut Ui, action: &mut Option<PickerAction>) {
        // Right to left: the clear button first, so the box takes exactly
        // what is left (a wider row would widen the panel).
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(w, ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if !self.filter.is_empty()
                    && ui
                        .small_button("\u{D7}")
                        .on_hover_text("clear the filter")
                        .clicked()
                {
                    self.filter.clear();
                }
                let r = ui.add(
                    TextEdit::singleline(&mut self.filter)
                        .hint_text("filter: project, name, port, command")
                        .desired_width(ui.available_width()),
                );
                // Enter opens the only match.
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let terms = model::terms(&self.filter);
                    let hits: Vec<u32> = self
                        .cards
                        .iter()
                        .filter(|c| model::matches(c, &terms))
                        .map(|c| c.pid)
                        .collect();
                    if hits.len() == 1 && !terms.is_empty() {
                        *action = Some(PickerAction::Open(hits));
                    }
                }
            },
        );
    }

    fn selection_bar(&mut self, ui: &mut Ui, action: &mut Option<PickerAction>) {
        let n = self.selected.len();
        ui.horizontal_wrapped(|ui| {
            let label = match n {
                1 => "Open 1 process".to_string(),
                n => format!("Open {n} processes"),
            };
            if ui
                .button(RichText::new(label).strong())
                .on_hover_text("one session per process, with all its ports")
                .clicked()
            {
                *action = Some(PickerAction::Open(self.selected.iter().copied().collect()));
                self.selected.clear();
            }
            if ui
                .small_button("Clear")
                .on_hover_text("unselect all")
                .clicked()
            {
                self.selected.clear();
            }
            let hidden = {
                let terms = model::terms(&self.filter);
                self.cards
                    .iter()
                    .filter(|c| self.selected.contains(&c.pid) && !model::matches(c, &terms))
                    .count()
            };
            if hidden > 0 {
                ui.label(
                    RichText::new(format!("{hidden} hidden by the filter"))
                        .weak()
                        .small(),
                );
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, groups: &[Group], action: &mut Option<PickerAction>) {
        let filtering = !model::terms(&self.filter).is_empty();
        if self.updated.is_none() && self.error.is_none() {
            empty_note(ui, "Looking for listening apps\u{2026}", None);
            return;
        }
        if self.cards.is_empty() && self.error.is_none() {
            empty_note(
                ui,
                "Nothing is listening on a local TCP port.",
                Some("Start your app, or run one below."),
            );
            return;
        }
        if filtering && groups.iter().all(|g| g.processes == 0) {
            empty_note(
                ui,
                &format!("Nothing matches \u{201C}{}\u{201D}.", self.filter.trim()),
                None,
            );
            ui.vertical_centered(|ui| {
                if ui.small_button("Clear filter").clicked() {
                    self.filter.clear();
                }
            });
            return;
        }
        for g in groups {
            let project = g.category == AppCategory::Project;
            if g.processes == 0 && (filtering || !project) {
                continue;
            }
            let open = filtering || !self.collapsed.contains(&g.category);
            if group_header(ui, g.category, g.processes, open).clicked() && !filtering {
                if open {
                    self.collapsed.insert(g.category);
                } else {
                    self.collapsed.remove(&g.category);
                }
            }
            if !open {
                continue;
            }
            if g.processes == 0 {
                empty_note(
                    ui,
                    "No projects of yours are listening.",
                    Some("Start your app, or run one below."),
                );
                ui.add_space(4.0);
                continue;
            }
            for row in &g.rows {
                match row {
                    Row::One(i) => {
                        let card = self.cards[*i].clone();
                        if project {
                            self.project_card(ui, &card, action);
                        } else {
                            self.line_card(ui, &card, 0.0, false, action);
                        }
                    }
                    Row::Siblings { key, members } => {
                        self.siblings(ui, key, members, action);
                    }
                }
            }
            ui.add_space(4.0);
        }
    }

    /// Background, hover, selection and the marks every card shares;
    /// handles clicks. Returns the content rect (inside the padding and
    /// gutter).
    fn card_frame(
        &mut self,
        ui: &mut Ui,
        card: &Card,
        height: f32,
        indent: f32,
        action: &mut Option<PickerAction>,
    ) -> (Rect, Response) {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
        let selected = self.selected.contains(&card.pid);
        let open = self.open.get(&card.pid).copied();
        let new = self.is_new(card.pid);
        let label = card.access_label();
        resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, &label));
        let v = ui.visuals();
        let bg = if selected {
            Some(v.selection.bg_fill)
        } else if resp.hovered() {
            Some(v.widgets.hovered.weak_bg_fill)
        } else if new {
            Some(Tone::Warn.fill(v))
        } else if open.is_some() {
            Some(Tone::Good.fill(v))
        } else {
            None
        };
        let painter = ui.painter();
        if let Some(bg) = bg {
            painter.rect_filled(rect, 4.0, bg);
        }
        if selected {
            painter.rect_stroke(rect, 4.0, v.selection.stroke, StrokeKind::Inside);
        }
        let gutter = Rect::from_min_size(
            pos2(rect.left() + PAD + indent, rect.top()),
            vec2(
                GUTTER,
                height.min(ui.text_style_height(&TextStyle::Body) + 10.0),
            ),
        );
        // The select box shows on hover and while selecting; otherwise the
        // open-session dot.
        let show_box = resp.hovered() || selected || !self.selected.is_empty();
        if show_box {
            let b = Rect::from_center_size(gutter.center(), vec2(11.0, 11.0));
            let br = ui.interact(b.expand(3.0), resp.id.with("select"), Sense::click());
            let name = format!("select {label}");
            br.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, selected, &name));
            let painter = ui.painter();
            let wv = if br.hovered() {
                &v.widgets.hovered
            } else {
                &v.widgets.inactive
            };
            painter.rect(b, 2.0, wv.bg_fill, wv.bg_stroke, StrokeKind::Inside);
            if selected {
                let c = v.selection.stroke.color;
                painter.line_segment(
                    [
                        b.left_center() + vec2(2.0, 0.0),
                        b.center_bottom() + vec2(0.0, -2.5),
                    ],
                    Stroke::new(1.8, c),
                );
                painter.line_segment(
                    [
                        b.center_bottom() + vec2(0.0, -2.5),
                        b.right_top() + vec2(-2.0, 2.5),
                    ],
                    Stroke::new(1.8, c),
                );
            }
            if br.clicked() {
                toggle(&mut self.selected, card.pid);
            }
        } else if let Some(color) = open {
            let c = color.unwrap_or_else(|| Tone::Good.color(v));
            ui.painter().circle_filled(gutter.center(), 4.0, c);
        }
        if resp.clicked() {
            let m = ui.input(|i| i.modifiers);
            if m.command || m.shift || m.ctrl {
                toggle(&mut self.selected, card.pid);
            } else {
                *action = Some(PickerAction::Open(vec![card.pid]));
            }
        }
        let content = Rect::from_min_max(
            pos2(gutter.right() + 2.0, rect.top()),
            pos2(rect.right() - PAD, rect.bottom()),
        );
        (content, resp)
    }

    /// Your project: name and port chips; runtime, label and pid under it.
    fn project_card(&mut self, ui: &mut Ui, card: &Card, action: &mut Option<PickerAction>) {
        let body = ui.text_style_height(&TextStyle::Body);
        let small = ui.text_style_height(&TextStyle::Small);
        let h = 5.0 + body + 2.0 + small + 6.0;
        let (c, resp) = self.card_frame(ui, card, h, 0.0, action);
        let v = ui.visuals().clone();
        let y1 = c.top() + 5.0;
        let new = self.is_new(card.pid);
        // Line 1, right to left: port chips, the "new" pill, the name.
        let mut right = c.right();
        let chips = fit_chips(ui, &card.ports, (c.width() - 70.0).max(48.0));
        for g in chips.iter().rev() {
            let r = Rect::from_min_size(
                pos2(right - g.size().x - 10.0, y1),
                vec2(g.size().x + 10.0, body),
            );
            ui.painter().rect_filled(r, 4.0, Tone::Info.fill(&v));
            ui.painter().galley(
                pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
                g.clone(),
                Tone::Info.color(&v),
            );
            right = r.left() - 3.0;
        }
        if new {
            right = new_pill(ui, right, y1, body);
        }
        let title = galley(
            ui,
            RichText::new(&card.app.title).strong(),
            (right - c.left() - 4.0).max(10.0),
        );
        ui.painter().galley(
            pos2(c.left(), y1 + (body - title.size().y) / 2.0),
            title,
            v.strong_text_color(),
        );
        // Line 2: runtime badge, label, pid.
        let y2 = y1 + body + 2.0;
        let hue = runtime_hue(card.app.runtime);
        let badge = galley(
            ui,
            RichText::new(runtime_badge(card.app.runtime))
                .small()
                .color(hue.color(&v)),
            80.0,
        );
        let br = Rect::from_min_size(pos2(c.left(), y2), vec2(badge.size().x + 8.0, small));
        ui.painter().rect_filled(br, 3.0, hue.fill(&v));
        ui.painter().galley(
            pos2(br.left() + 4.0, br.center().y - badge.size().y / 2.0),
            badge,
            hue.color(&v),
        );
        let sub = galley(
            ui,
            RichText::new(format!("{}  \u{B7}  pid {}", card.subtitle(), card.pid))
                .small()
                .color(v.weak_text_color()),
            (c.right() - br.right() - 6.0).max(10.0),
        );
        ui.painter().galley(
            pos2(br.right() + 6.0, br.center().y - sub.size().y / 2.0),
            sub,
            v.weak_text_color(),
        );
        self.tooltip(resp, card);
    }

    /// A one-line row: name, a muted label, port chips.
    fn line_card(
        &mut self,
        ui: &mut Ui,
        card: &Card,
        indent: f32,
        member: bool,
        action: &mut Option<PickerAction>,
    ) {
        let body = ui.text_style_height(&TextStyle::Body);
        let h = body + 8.0;
        let (c, resp) = self.card_frame(ui, card, h, indent, action);
        let v = ui.visuals().clone();
        let y = c.top() + 4.0;
        let mut right = c.right();
        let chips = fit_chips(ui, &card.ports, (c.width() - 60.0).max(48.0));
        for g in chips.iter().rev() {
            let r = Rect::from_min_size(
                pos2(right - g.size().x - 10.0, y),
                vec2(g.size().x + 10.0, body),
            );
            ui.painter().rect_filled(r, 4.0, Tone::Info.fill(&v));
            ui.painter().galley(
                pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
                g.clone(),
                Tone::Info.color(&v),
            );
            right = r.left() - 3.0;
        }
        if self.is_new(card.pid) {
            right = new_pill(ui, right, y, body);
        }
        // A member of a folded group is told apart by where it runs.
        let (name, sub) = if member {
            (
                card.app
                    .project
                    .clone()
                    .unwrap_or_else(|| format!("pid {}", card.pid)),
                if card.app.project.is_some() {
                    format!("pid {}", card.pid)
                } else {
                    String::new()
                },
            )
        } else {
            (card.app.title.clone(), card.app.label.clone())
        };
        let room = (right - c.left() - 4.0).max(10.0);
        let title = galley(ui, RichText::new(name).color(v.text_color()), room);
        let tw = title.size().x;
        ui.painter().galley(
            pos2(c.left(), y + (body - title.size().y) / 2.0),
            title,
            v.text_color(),
        );
        if !sub.is_empty() && room - tw > 30.0 {
            let s = galley(
                ui,
                RichText::new(sub).small().color(v.weak_text_color()),
                room - tw - 8.0,
            );
            ui.painter().galley(
                pos2(c.left() + tw + 8.0, y + (body - s.size().y) / 2.0 + 1.0),
                s,
                v.weak_text_color(),
            );
        }
        self.tooltip(resp, card);
    }

    /// Identical siblings: one row (`claude ×4`) that unfolds into them.
    fn siblings(
        &mut self,
        ui: &mut Ui,
        key: &str,
        members: &[usize],
        action: &mut Option<PickerAction>,
    ) {
        let first = self.cards[members[0]].clone();
        let unfolded = self.expanded.contains(key);
        let body = ui.text_style_height(&TextStyle::Body);
        let h = body + 8.0;
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        let n = members.len();
        let label = format!("{} \u{D7}{n}", first.app.title);
        resp.widget_info(|| {
            WidgetInfo::selected(WidgetType::CollapsingHeader, true, unfolded, &label)
        });
        let v = ui.visuals().clone();
        let any_open = members
            .iter()
            .any(|&i| self.open.contains_key(&self.cards[i].pid));
        let any_new = members.iter().any(|&i| self.is_new(self.cards[i].pid));
        let bg = if resp.hovered() {
            Some(v.widgets.hovered.weak_bg_fill)
        } else if any_new {
            Some(Tone::Warn.fill(&v))
        } else if any_open {
            Some(Tone::Good.fill(&v))
        } else {
            None
        };
        if let Some(bg) = bg {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let gutter = Rect::from_min_size(pos2(rect.left() + PAD, rect.top()), vec2(GUTTER, h));
        triangle(ui, gutter.center(), unfolded, v.weak_text_color());
        let c = Rect::from_min_max(
            pos2(gutter.right() + 2.0, rect.top()),
            pos2(rect.right() - PAD, rect.bottom()),
        );
        let y = c.top() + 4.0;
        let ports: Vec<u16> = {
            let mut p: Vec<u16> = members
                .iter()
                .flat_map(|&i| self.cards[i].ports.clone())
                .collect();
            p.sort_unstable();
            p
        };
        let mut right = c.right();
        let chips = fit_chips(ui, &ports, (c.width() - 90.0).max(48.0));
        for g in chips.iter().rev() {
            let r = Rect::from_min_size(
                pos2(right - g.size().x - 10.0, y),
                vec2(g.size().x + 10.0, body),
            );
            ui.painter().rect_filled(r, 4.0, Tone::Info.fill(&v));
            ui.painter().galley(
                pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
                g.clone(),
                Tone::Info.color(&v),
            );
            right = r.left() - 3.0;
        }
        let room = (right - c.left() - 4.0).max(10.0);
        let title = galley(
            ui,
            RichText::new(&first.app.title).color(v.text_color()),
            room,
        );
        let tw = title.size().x;
        ui.painter().galley(
            pos2(c.left(), y + (body - title.size().y) / 2.0),
            title,
            v.text_color(),
        );
        let count = galley(
            ui,
            RichText::new(format!("\u{D7}{n}"))
                .small()
                .color(v.weak_text_color()),
            40.0,
        );
        if room - tw > count.size().x + 6.0 {
            ui.painter().galley(
                pos2(c.left() + tw + 5.0, y + (body - count.size().y) / 2.0 + 1.0),
                count,
                v.weak_text_color(),
            );
        }
        let resp = resp.on_hover_text(format!(
            "{n} {} processes ({}). Click to {} them.",
            first.app.title,
            members
                .iter()
                .map(|&i| format!("pid {}", self.cards[i].pid))
                .collect::<Vec<_>>()
                .join(", "),
            if unfolded { "fold" } else { "list" }
        ));
        if resp.clicked() {
            if unfolded {
                self.expanded.remove(key);
            } else {
                self.expanded.insert(key.to_string());
            }
        }
        if unfolded {
            for &i in members {
                let card = self.cards[i].clone();
                self.line_card(ui, &card, 12.0, true, action);
            }
        }
    }

    /// The details a card leaves out: command line, directories, ports.
    fn tooltip(&self, resp: Response, card: &Card) {
        let open = self.open.contains_key(&card.pid);
        resp.on_hover_ui(|ui| {
            ui.set_max_width(440.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&card.app.title).strong());
                let hue = runtime_hue(card.app.runtime);
                ui.label(
                    RichText::new(runtime_badge(card.app.runtime))
                        .small()
                        .color(hue.of(ui))
                        .background_color(hue.fill_of(ui)),
                );
                if !card.app.label.is_empty() {
                    ui.label(RichText::new(&card.app.label).weak());
                }
            });
            ui.add_space(2.0);
            let home = self.home.as_deref();
            let mut rows: Vec<(&str, String)> = Vec::new();
            let mut pid = format!("{}", card.pid);
            if card.name != card.app.title {
                pid.push_str(&format!("  \u{B7}  {}", card.name));
            }
            if let Some(t) = card.app.started_ms {
                pid.push_str(&format!("  \u{B7}  started {} ({} ago)", hh_mm(t), ago(t)));
            }
            rows.push(("pid", pid));
            let bound: Vec<String> = card
                .bound
                .iter()
                .map(|(p, a)| {
                    let addrs: Vec<String> = a.iter().map(|x| x.to_string()).collect();
                    if addrs.is_empty() {
                        format!(":{p}")
                    } else {
                        format!(":{p} on {}", addrs.join(", "))
                    }
                })
                .collect();
            rows.push(("ports", bound.join("; ")));
            if let Some(root) = &card.app.project_root {
                rows.push(("project", tilde(root, home)));
            }
            if let Some(cwd) = &card.app.cwd
                && card.app.project_root.as_deref() != Some(cwd.as_str())
            {
                rows.push(("cwd", tilde(cwd, home)));
            }
            if let Some(exe) = &card.app.exe {
                rows.push(("exe", tilde(exe, home)));
            }
            rows.push((
                "command",
                if card.command.is_empty() {
                    "(not readable: another user's process)".to_string()
                } else {
                    card.command.clone()
                },
            ));
            for (k, v) in rows {
                ui.horizontal_top(|ui| {
                    let h = ui.text_style_height(&TextStyle::Small);
                    ui.allocate_ui_with_layout(
                        vec2(52.0, h),
                        egui::Layout::left_to_right(egui::Align::Min),
                        |ui| {
                            ui.set_min_width(52.0);
                            ui.label(RichText::new(k).small().weak());
                        },
                    );
                    let text = RichText::new(v).small();
                    let text = if k == "command" {
                        text.family(egui::FontFamily::Monospace)
                    } else {
                        text
                    };
                    ui.add(egui::Label::new(text).wrap());
                });
            }
            ui.add_space(2.0);
            ui.label(
                RichText::new(if open {
                    "Open: click to show its tab."
                } else if cfg!(target_os = "macos") {
                    "Click to open. Cmd- or shift-click to select several."
                } else {
                    "Click to open. Ctrl- or shift-click to select several."
                })
                .weak()
                .small(),
            );
        });
    }

    /// The run box: a command to start under earwig, and "Decrypt HTTPS".
    pub fn run_box(&mut self, ui: &mut Ui) -> Option<PickerAction> {
        let mut action = None;
        ui.horizontal(|ui| {
            let r = ui.add(
                TextEdit::singleline(&mut self.command)
                    .hint_text("e.g. cargo run --bin server")
                    .desired_width((ui.available_width() - 44.0).max(60.0)),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Run").clicked() || enter) && !self.command.trim().is_empty() {
                action = Some(PickerAction::Launch(self.command.trim().to_string()));
            }
        });
        ui.checkbox(
            &mut self.decrypt_https,
            "Decrypt HTTPS (launch through proxy)",
        )
        .on_hover_text(
            "Starts earwig's local proxy on 127.0.0.1 and gives only this program \
             proxy and CA variables (HTTPS_PROXY, SSL_CERT_FILE, NODE_EXTRA_CA_CERTS, ...), \
             so its HTTPS requests and responses can be shown. Nothing system-wide changes; \
             apps that ignore the variables or pin certificates are not decrypted. \
             Credentials are redacted. Already-running processes cannot be redirected.",
        );
        action
    }
}

fn toggle(set: &mut BTreeSet<u32>, pid: u32) {
    if !set.remove(&pid) {
        set.insert(pid);
    }
}

/// `text` laid out on one line, cut with `…` at `width`.
fn galley(ui: &Ui, text: RichText, width: f32) -> Arc<Galley> {
    egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width.max(1.0),
        TextStyle::Body,
    )
}

/// Port chips that fit in `room`: as many as fit, then `+N`.
fn fit_chips(ui: &Ui, ports: &[u16], room: f32) -> Vec<Arc<Galley>> {
    let mk = |s: String| galley(ui, RichText::new(s).small(), 200.0);
    let all: Vec<Arc<Galley>> = ports.iter().map(|p| mk(format!(":{p}"))).collect();
    let width = |gs: &[Arc<Galley>]| gs.iter().map(|g| g.size().x + 13.0).sum::<f32>();
    if width(&all) <= room || all.len() <= 1 {
        return all;
    }
    for keep in (1..all.len()).rev() {
        let mut v = all[..keep].to_vec();
        v.push(mk(format!("+{}", all.len() - keep)));
        if width(&v) <= room || keep == 1 {
            return v;
        }
    }
    all
}

/// The "new" pill, right-aligned at `right`; returns its left edge.
fn new_pill(ui: &Ui, right: f32, y: f32, h: f32) -> f32 {
    let v = ui.visuals();
    let g = galley(ui, RichText::new("new").small().strong(), 40.0);
    let r = Rect::from_min_size(
        pos2(right - g.size().x - 10.0, y),
        vec2(g.size().x + 10.0, h),
    );
    ui.painter().rect(
        r,
        4.0,
        Tone::Warn.fill(v),
        Stroke::new(1.0, Tone::Warn.color(v)),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
        g,
        Tone::Warn.color(v),
    );
    r.left() - 4.0
}

/// A folding triangle (▸ closed, ▾ open), painted.
fn triangle(ui: &Ui, center: egui::Pos2, open: bool, color: Color32) {
    let s = 4.0;
    let pts = if open {
        vec![
            center + vec2(-s, -s * 0.6),
            center + vec2(s, -s * 0.6),
            center + vec2(0.0, s * 0.8),
        ]
    } else {
        vec![
            center + vec2(-s * 0.6, -s),
            center + vec2(-s * 0.6, s),
            center + vec2(s * 0.8, 0.0),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// A group's heading: triangle, name in the group's colour, count.
/// Label of the "name projects by folder" choice.
pub const NAME_BY_FOLDER: &str = "Folder";
/// Label of the "name projects by package name" choice.
pub const NAME_BY_PACKAGE: &str = "Package";

/// "Name projects by: Folder | Package": two joined small buttons, drawn
/// right to left. Changes `naming` when one is clicked.
fn naming_control(ui: &mut Ui, naming: &mut ProjectNaming) {
    let hover = |n: ProjectNaming| match n {
        ProjectNaming::Package => {
            "Name your projects by the package name their manifest gives (Cargo.toml, \
             package.json, pyproject.toml, go.mod); the folder when there is none. \
             The Overview shows the folder too."
        }
        _ => "Name your projects by their folder (apiserver for ~/src/apiserver).",
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding = vec2(4.0, 0.0);
        for (n, label) in [
            (ProjectNaming::Package, NAME_BY_PACKAGE),
            (ProjectNaming::Folder, NAME_BY_FOLDER),
        ] {
            let r = ui
                .add(egui::Button::selectable(
                    *naming == n,
                    RichText::new(label).small(),
                ))
                .on_hover_text(hover(n));
            if r.clicked() {
                *naming = n;
            }
        }
    });
    ui.label(RichText::new("Names:").weak().small())
        .on_hover_text("how your projects are named in this list, tabs and the Overview");
}

fn group_header(ui: &mut Ui, cat: AppCategory, count: usize, open: bool) -> Response {
    let body = ui.text_style_height(&TextStyle::Body);
    let h = body + 6.0;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let label = format!("{} ({count})", cat.label());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::CollapsingHeader, true, open, &label));
    let v = ui.visuals().clone();
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
    }
    let hue = category_hue(cat);
    let tri = pos2(rect.left() + PAD + GUTTER / 2.0, rect.center().y);
    triangle(ui, tri, open, hue.color(&v));
    let x = rect.left() + PAD + GUTTER + 2.0;
    let name = galley(
        ui,
        RichText::new(cat.label()).strong().color(hue.color(&v)),
        (rect.right() - x - 40.0).max(10.0),
    );
    let nw = name.size().x;
    ui.painter().galley(
        pos2(x, rect.center().y - name.size().y / 2.0),
        name,
        hue.color(&v),
    );
    let n = galley(ui, RichText::new(count.to_string()).small(), 60.0);
    let r = Rect::from_min_size(
        pos2(x + nw + 6.0, rect.center().y - body / 2.0 + 1.0),
        vec2(n.size().x + 10.0, body - 2.0),
    );
    ui.painter().rect_filled(r, 7.0, hue.fill(&v));
    ui.painter().galley(
        pos2(r.left() + 5.0, r.center().y - n.size().y / 2.0),
        n,
        hue.color(&v),
    );
    resp
}

/// A muted note in place of a list.
fn empty_note(ui: &mut Ui, title: &str, hint: Option<&str>) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD + GUTTER + 2.0);
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(title).weak()).wrap());
            if let Some(h) = hint {
                ui.add(egui::Label::new(RichText::new(h).weak().small()).wrap());
            }
        });
    });
    ui.add_space(4.0);
}

/// `~/x` for a path in the home folder.
fn tilde(p: &str, home: Option<&str>) -> String {
    match home.and_then(|h| p.strip_prefix(h)) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// `HH:MM` in local time.
fn hh_mm(t: earwig_core::Millis) -> String {
    let s = clock_secs(t);
    s.get(..5).unwrap_or(&s).to_string()
}

/// "5s", "3m", "2h", "4d" since `t`.
fn ago(t: earwig_core::Millis) -> String {
    let s = now_ms().saturating_sub(t) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_nobody_draws_holds_only_the_newest_scan() {
        let mut p = ListenerPicker::with_listeners(Vec::new());
        for i in 0..1000 {
            publish(&p.latest, Err(format!("scan {i}")));
        }
        p.drain();
        assert_eq!(p.error.as_deref(), Some("scan 999"));
        assert!(p.latest.lock().unwrap().is_none(), "taken");
    }
}
