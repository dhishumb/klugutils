//! The popup: a search field over three tabs — clips (recent copies),
//! pinned, and secrets. One `eframe::App`; the window stays hidden until
//! a hotkey or tray click arrives on the event channel.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, FontId, Key, Layout, Modifiers, RichText, Sense, Stroke, TextStyle,
    ThemePreference, Ui, ViewportCommand,
};

use crate::clipboard::{self, Entry, SlotItem, Snapshot};
use crate::color;
use crate::config::{self, Config, Theme};
use crate::platform::{self, MOD_LABEL};
use crate::secrets::{self, SecretRef};
use crate::settings;
use crate::{Event, Hotkeys, focus, paste};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Clips,
    Pinned,
    Secrets,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Clips, Tab::Pinned, Tab::Secrets];

    fn label(self) -> &'static str {
        match self {
            Tab::Clips => "CLIPS",
            Tab::Pinned => "PINNED",
            Tab::Secrets => "SECRETS",
        }
    }

    fn next(self) -> Tab {
        match self {
            Tab::Clips => Tab::Pinned,
            Tab::Pinned => Tab::Secrets,
            Tab::Secrets => Tab::Clips,
        }
    }

    fn prev(self) -> Tab {
        match self {
            Tab::Clips => Tab::Secrets,
            Tab::Pinned => Tab::Clips,
            Tab::Secrets => Tab::Pinned,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Search,
    /// The search field is the label for the secret being created.
    SaveSecret {
        entry_id: u64,
    },
    /// The search field is the new name for an entry or secret (⌘L).
    Rename {
        id: u64,
        is_secret: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    List,
    Settings,
}

#[derive(Clone)]
enum Item {
    Entry(Entry),
    Secret(SecretRef),
}

/// Mirrors `HoarderApp::visible` for the bridge threads in `main.rs`, which
/// must know whether a frame will run (visible) or whether they have to
/// act without one (hidden).
pub static VISIBLE: AtomicBool = AtomicBool::new(false);

/// After showing, the window reports "unfocused" for a frame or two until
/// the OS makes it key. Don't treat that as the user clicking away.
const FOCUS_GRACE: Duration = Duration::from_millis(1000);
const ROW_HEIGHT: f32 = 22.0;
const TABS_WIDTH: f32 = 170.0;
/// Room reserved at the right of a row for the "⌃⇧N" slot badge.
const BADGE_WIDTH: f32 = 34.0;

const DIGIT_KEYS: [(Key, u8); 9] = [
    (Key::Num1, 1),
    (Key::Num2, 2),
    (Key::Num3, 3),
    (Key::Num4, 4),
    (Key::Num5, 5),
    (Key::Num6, 6),
    (Key::Num7, 7),
    (Key::Num8, 8),
    (Key::Num9, 9),
];

struct Palette {
    bg: Color32,
    fg: Color32,
    dim: Color32,
    border: Color32,
    hover: Color32,
    selection: Color32,
    accent: Color32,
}

pub struct HoarderApp {
    rx: Receiver<Event>,
    _hotkeys: Hotkeys,
    _tray: Option<tray_icon::TrayIcon>,

    visible: bool,
    shown_at: Option<Instant>,
    window_configured: bool,
    /// Can we synthesize the paste keystroke? Re-checked on every show so
    /// the banner clears as soon as the grant lands (no restart needed).
    accessibility_ok: bool,

    tab: Tab,
    mode: Mode,
    view: View,
    query: String,
    selected: usize,
    scroll_to_selected: bool,
    focus_search: bool,

    snap: Snapshot,
    snap_gen: u64,
    cfg: Config,
    cfg_gen: u64,
    applied_size: (u32, u32),
    theme_pref: Option<ThemePreference>,

    settings: settings::Panel,
}

impl HoarderApp {
    pub fn new(
        ctx: &egui::Context,
        rx: Receiver<Event>,
        hotkeys: Hotkeys,
        tray: Option<tray_icon::TrayIcon>,
    ) -> Self {
        ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(13.0));
            s.text_styles
                .insert(TextStyle::Button, FontId::proportional(12.5));
            s.text_styles
                .insert(TextStyle::Small, FontId::proportional(10.5));
            s.spacing.item_spacing = egui::vec2(6.0, 4.0);
            s.spacing.button_padding = egui::vec2(8.0, 3.0);
        });
        let cfg = config::get();
        Self {
            rx,
            _hotkeys: hotkeys,
            _tray: tray,
            visible: false,
            accessibility_ok: platform::accessibility_trusted(false),
            shown_at: None,
            window_configured: false,
            tab: Tab::Clips,
            mode: Mode::Search,
            view: View::List,
            query: String::new(),
            selected: 0,
            scroll_to_selected: false,
            focus_search: false,
            snap: Snapshot::default(),
            snap_gen: u64::MAX,
            applied_size: (cfg.popup_width, cfg.popup_height),
            cfg_gen: config::generation(),
            cfg,
            theme_pref: None,
            settings: settings::Panel,
        }
    }

    // ───────────────────────── state sync ─────────────────────────

    fn sync_config(&mut self, ctx: &egui::Context) {
        let g = config::generation();
        if g != self.cfg_gen {
            self.cfg_gen = g;
            let c = config::get();
            if c != self.cfg {
                self.cfg = c;
            }
        }
        let size = (self.cfg.popup_width, self.cfg.popup_height);
        if size != self.applied_size {
            self.applied_size = size;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                size.0 as f32,
                size.1 as f32,
            )));
            if self.visible {
                self.reposition(ctx);
            }
        }
        let pref = match self.cfg.theme {
            Theme::Auto => ThemePreference::System,
            Theme::Custom => {
                let bg = color::parse(&self.cfg.background_color).unwrap_or(Color32::BLACK);
                if color::luminance(bg) < 0.5 {
                    ThemePreference::Dark
                } else {
                    ThemePreference::Light
                }
            }
        };
        if self.theme_pref != Some(pref) {
            self.theme_pref = Some(pref);
            ctx.set_theme(pref);
        }
    }

    fn sync_snapshot(&mut self) {
        let g = clipboard::generation();
        if g != self.snap_gen {
            self.snap_gen = g;
            let s = clipboard::snapshot();
            if s != self.snap {
                self.snap = s;
            }
        }
    }

    fn palette(&self, ctx: &egui::Context) -> Palette {
        let (custom_bg, custom_fg) = match self.cfg.theme {
            Theme::Custom => (
                color::parse(&self.cfg.background_color),
                color::parse(&self.cfg.text_color),
            ),
            Theme::Auto => (None, None),
        };
        let dark = match custom_bg {
            Some(bg) => color::luminance(bg) < 0.5,
            None => ctx.theme() == egui::Theme::Dark,
        };
        let accent = Color32::from_rgb(10, 132, 255);
        if dark {
            Palette {
                bg: custom_bg.unwrap_or(Color32::from_rgba_unmultiplied(30, 30, 32, 247)),
                fg: custom_fg.unwrap_or(Color32::from_rgba_unmultiplied(255, 255, 255, 230)),
                dim: Color32::from_rgba_unmultiplied(255, 255, 255, 110),
                border: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                hover: Color32::from_rgba_unmultiplied(255, 255, 255, 13),
                selection: Color32::from_rgba_unmultiplied(10, 132, 255, 72),
                accent,
            }
        } else {
            Palette {
                bg: custom_bg.unwrap_or(Color32::from_rgba_unmultiplied(250, 250, 250, 250)),
                fg: custom_fg.unwrap_or(Color32::from_rgba_unmultiplied(0, 0, 0, 220)),
                dim: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                border: Color32::from_rgba_unmultiplied(0, 0, 0, 26),
                hover: Color32::from_rgba_unmultiplied(0, 0, 0, 10),
                selection: Color32::from_rgba_unmultiplied(10, 132, 255, 44),
                accent,
            }
        }
    }

    // ───────────────────────── show / hide ─────────────────────────

    fn reposition(&self, ctx: &egui::Context) {
        if let Some(p) = platform::popup_position(&self.cfg, ctx.pixels_per_point()) {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(p));
        }
    }

    fn show(&mut self, ctx: &egui::Context) {
        eprintln!("hoarder: popup show");
        // Snapshot the frontmost app BEFORE we take focus, so paste can
        // hand focus back to it.
        focus::capture_prev_app();
        self.accessibility_ok = platform::accessibility_trusted(false);
        self.query.clear();
        self.selected = 0;
        self.mode = Mode::Search;
        self.scroll_to_selected = true;
        self.focus_search = true;
        self.reposition(ctx);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.visible = true;
        VISIBLE.store(true, Ordering::Release);
        self.shown_at = Some(Instant::now());
    }

    fn hide(&mut self, ctx: &egui::Context) {
        if self.visible {
            eprintln!("hoarder: popup hide");
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.visible = false;
        VISIBLE.store(false, Ordering::Release);
        self.shown_at = None;
    }

    fn handle_event(&mut self, ctx: &egui::Context, ev: Event) {
        match ev {
            Event::Toggle => {
                if self.visible {
                    self.hide(ctx);
                } else {
                    self.show(ctx);
                }
            }
            Event::Show => {
                if !self.visible {
                    self.show(ctx);
                }
            }
            Event::ShowSettings => {
                if !self.visible {
                    self.show(ctx);
                }
                self.view = View::Settings;
            }
            Event::PasteSlot(n) => self.paste_slot(ctx, n),
            // Handled on the bridge thread (main::dispatch); never queued.
            Event::Copy => {}
            Event::Quit => crate::quit_now(),
        }
    }

    // ───────────────────────── actions ─────────────────────────

    /// Hide, give focus back to the app that had it, and paste on a
    /// worker thread (keychain fetch + clipboard write + key synth).
    fn paste_item(&mut self, ctx: &egui::Context, item: Item) {
        self.hide(ctx);
        std::thread::spawn(move || match item {
            Item::Entry(e) => paste::paste_text(e.text.to_string(), true),
            Item::Secret(s) => match secrets::fetch(s.id) {
                Ok(v) => paste::paste_secret(v, true),
                Err(e) => eprintln!("hoarder: secret fetch failed: {e}"),
            },
        });
    }

    /// A slot hotkey while the popup is open: close it, hand focus back,
    /// then paste. (When the popup is hidden the bridge thread calls
    /// `paste_slot_direct` itself — no frame runs in that state.)
    fn paste_slot(&mut self, ctx: &egui::Context, slot: usize) {
        self.hide(ctx);
        paste_slot_direct_with(slot, true);
    }

    fn items(&self) -> Vec<Item> {
        let q = match self.mode {
            Mode::Search => self.query.trim().to_lowercase(),
            Mode::SaveSecret { .. } | Mode::Rename { .. } => String::new(),
        };
        let matches = |t: &str| q.is_empty() || t.to_lowercase().contains(&q);
        let entry_matches = |e: &Entry| matches(&e.text) || e.label.as_deref().is_some_and(matches);
        match self.tab {
            Tab::Clips => self
                .snap
                .history
                .iter()
                .filter(|e| entry_matches(e))
                .cloned()
                .map(Item::Entry)
                .collect(),
            Tab::Pinned => self
                .snap
                .permanent
                .iter()
                .filter(|e| entry_matches(e))
                .cloned()
                .map(Item::Entry)
                .collect(),
            Tab::Secrets => self
                .snap
                .secrets
                .iter()
                .filter(|s| matches(&s.label))
                .cloned()
                .map(Item::Secret)
                .collect(),
        }
    }

    fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.selected = 0;
            self.scroll_to_selected = true;
        }
        self.focus_search = true;
    }

    fn handle_keys(&mut self, ctx: &egui::Context, items: &[Item]) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        // Control, not ⌘: plyterm and friends use ⌘-hold chords, and the
        // popup's keys should never collide with those habits.
        let cmd = Modifiers::CTRL;

        if self.view == View::Settings {
            if consume(Modifiers::NONE, Key::Escape) {
                self.view = View::List;
                self.focus_search = true;
            }
            return;
        }

        let in_save = !matches!(self.mode, Mode::Search);
        if consume(Modifiers::NONE, Key::Escape) {
            if in_save {
                self.mode = Mode::Search;
                self.query.clear();
            } else {
                self.hide(ctx);
            }
        }
        if !in_save {
            if consume(Modifiers::NONE, Key::ArrowDown) && self.selected + 1 < items.len() {
                self.selected += 1;
                self.scroll_to_selected = true;
            }
            if consume(Modifiers::NONE, Key::ArrowUp) && self.selected > 0 {
                self.selected -= 1;
                self.scroll_to_selected = true;
            }
            if consume(Modifiers::NONE, Key::Tab) {
                self.switch_tab(self.tab.next());
            }
            if consume(Modifiers::SHIFT, Key::Tab) {
                self.switch_tab(self.tab.prev());
            }
            if consume(cmd, Key::P)
                && let Some(Item::Entry(e)) = items.get(self.selected)
            {
                clipboard::toggle_pin(e.id);
            }
            if consume(cmd, Key::E) {
                match items.get(self.selected) {
                    Some(Item::Entry(e)) => {
                        self.mode = Mode::SaveSecret { entry_id: e.id };
                        self.query.clear();
                        self.focus_search = true;
                    }
                    _ => eprintln!("hoarder: nothing to save as secret"),
                }
            }
            if consume(cmd, Key::Backspace) || consume(cmd, Key::Delete) {
                match items.get(self.selected) {
                    Some(Item::Entry(e)) => {
                        clipboard::delete_entry(e.id);
                    }
                    Some(Item::Secret(s)) => clipboard::delete_secret(s.id),
                    None => {}
                }
            }
            if consume(cmd, Key::Comma) {
                self.view = View::Settings;
            }
            // ⌘L: name the highlighted item (secrets: rename).
            if consume(cmd, Key::L) {
                match items.get(self.selected) {
                    Some(Item::Entry(e)) => {
                        self.mode = Mode::Rename {
                            id: e.id,
                            is_secret: false,
                        };
                        self.query = e.label.clone().unwrap_or_default();
                        self.focus_search = true;
                    }
                    Some(Item::Secret(r)) => {
                        self.mode = Mode::Rename {
                            id: r.id,
                            is_secret: true,
                        };
                        self.query = r.label.clone();
                        self.focus_search = true;
                    }
                    None => {}
                }
            }
            // ⌘1–⌘9: give the highlighted item that slot hotkey. On the
            // Clips tab the item is pinned first, so the slot survives
            // history eviction.
            for (key, slot) in DIGIT_KEYS {
                if consume(cmd, key) {
                    match items.get(self.selected) {
                        Some(Item::Entry(e)) => {
                            if self.tab == Tab::Clips {
                                clipboard::toggle_pin(e.id);
                            }
                            clipboard::assign_slot(e.id, slot);
                        }
                        Some(Item::Secret(r)) => {
                            clipboard::assign_slot(r.id, slot);
                        }
                        None => {}
                    }
                }
            }
        }
        if consume(Modifiers::NONE, Key::Enter) {
            match self.mode {
                Mode::Search => {
                    if let Some(item) = items.get(self.selected) {
                        self.paste_item(ctx, item.clone());
                    }
                }
                Mode::SaveSecret { entry_id } => {
                    let label = self.query.trim().to_string();
                    if !label.is_empty() && clipboard::save_as_secret(entry_id, label) {
                        self.mode = Mode::Search;
                        self.query.clear();
                        self.hide(ctx);
                    }
                }
                Mode::Rename { id, is_secret } => {
                    let label = self.query.trim().to_string();
                    let ok = if is_secret {
                        clipboard::rename_secret(id, label)
                    } else {
                        clipboard::set_label(id, Some(label))
                    };
                    if ok {
                        self.mode = Mode::Search;
                        self.query.clear();
                        self.focus_search = true;
                    }
                }
            }
        }
    }

    // ───────────────────────── drawing ─────────────────────────

    fn draw_header(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            let hint = match self.mode {
                Mode::Search => "Search",
                Mode::SaveSecret { .. } => "Name this secret, then ⏎",
                Mode::Rename {
                    is_secret: true, ..
                } => "Rename secret, then ⏎",
                Mode::Rename { .. } => "Name this item (empty clears), then ⏎",
            };
            let edit = egui::TextEdit::singleline(&mut self.query)
                .hint_text(RichText::new(hint).color(pal.dim))
                .text_color(pal.fg)
                .frame(egui::Frame::NONE)
                .lock_focus(true)
                .desired_width((ui.available_width() - TABS_WIDTH).max(60.0));
            let resp = ui.add(edit);
            // The search box owns keyboard focus whenever the list is
            // showing; nothing else in this view takes input.
            if self.focus_search || ui.memory(|m| m.focused().is_none()) {
                resp.request_focus();
                self.focus_search = false;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.cfg.capture_paused {
                    ui.label(RichText::new("paused").size(10.0).color(pal.dim));
                }
                for tab in Tab::ALL.iter().rev() {
                    let active = *tab == self.tab;
                    let color = if active { pal.fg } else { pal.dim };
                    let r = ui.add(
                        egui::Label::new(RichText::new(tab.label()).size(10.0).color(color))
                            .sense(Sense::click())
                            .selectable(false),
                    );
                    if active {
                        ui.painter().hline(
                            r.rect.x_range(),
                            r.rect.bottom() + 2.0,
                            Stroke::new(1.0, pal.accent),
                        );
                    }
                    if r.clicked() {
                        self.switch_tab(*tab);
                    }
                }
            });
        });
        let r = ui.available_rect_before_wrap();
        ui.painter()
            .hline(r.x_range(), r.top() + 2.0, Stroke::new(1.0, pal.border));
        ui.add_space(6.0);
    }

    /// Shown while the paste keystroke would be dropped: without the
    /// Accessibility grant, Enter only puts the item on the clipboard.
    fn draw_permission_banner(&mut self, ui: &mut Ui, pal: &Palette) {
        let text = RichText::new(
            "Paste needs Accessibility access. Click to open System Settings and enable Hoarder.",
        )
        .size(11.0)
        .color(pal.accent);
        let r = ui
            .add(
                egui::Label::new(text)
                    .sense(Sense::click())
                    .selectable(false),
            )
            .on_hover_text(
                "Or turn off \"Paste on select\" in Settings and paste with ⌘v yourself.",
            );
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            platform::open_accessibility_settings();
            platform::accessibility_trusted(true);
        }
        ui.add_space(4.0);
    }

    fn draw_list(&mut self, ui: &mut Ui, pal: &Palette, items: &[Item]) -> Option<usize> {
        if items.is_empty() {
            let total = match self.tab {
                Tab::Clips => self.snap.history.len(),
                Tab::Pinned => self.snap.permanent.len(),
                Tab::Secrets => self.snap.secrets.len(),
            };
            let msg = match (self.tab, total) {
                (Tab::Clips, 0) => "Nothing copied yet.".to_string(),
                (Tab::Pinned, 0) => {
                    format!("No pinned clips. Select a clip and press {MOD_LABEL}p.")
                }
                (Tab::Secrets, 0) => format!("No secrets. Select a clip and press {MOD_LABEL}e."),
                _ => "No matches.".to_string(),
            };
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(msg).color(pal.dim));
            });
            return None;
        }

        let mut clicked = None;
        let font = FontId::proportional(13.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    let selected = i == self.selected;
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        Sense::click(),
                    );
                    if selected {
                        ui.painter().rect_filled(rect, 4.0, pal.selection);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 4.0, pal.hover);
                    }
                    let (label, slot) = match item {
                        Item::Entry(e) => (e.label.as_deref(), e.slot),
                        Item::Secret(r) => (None, r.slot),
                    };
                    let text_width =
                        rect.width() - 12.0 - if slot.is_some() { BADGE_WIDTH } else { 0.0 };
                    let mut job = LayoutJob {
                        wrap: TextWrapping::truncate_at_width(text_width),
                        ..Default::default()
                    };
                    if let Some(label) = label {
                        job.append(label, 0.0, egui::TextFormat::simple(font.clone(), pal.fg));
                        job.append("  ", 0.0, egui::TextFormat::simple(font.clone(), pal.dim));
                        job.append(
                            &preview(item),
                            0.0,
                            egui::TextFormat::simple(font.clone(), pal.dim),
                        );
                    } else {
                        job.append(
                            &preview(item),
                            0.0,
                            egui::TextFormat::simple(font.clone(), pal.fg),
                        );
                    }
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let pos =
                        egui::pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0);
                    ui.painter().galley(pos, galley, pal.fg);
                    if let Some(n) = slot {
                        ui.painter().text(
                            egui::pos2(rect.right() - 6.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            platform::accel_label(&format!("{}+{n}", self.cfg.slot_modifier)),
                            FontId::proportional(10.0),
                            pal.dim,
                        );
                    }
                    if selected && self.scroll_to_selected {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        self.scroll_to_selected = false;
        clicked
    }
}

/// Slot hotkeys (⌃⇧1–9 by default) paste without the popup: slot 1 is the first
/// pinned item, then recent clips, then secrets. Safe from any thread.
pub fn paste_slot_direct(slot: usize) {
    paste_slot_direct_with(slot, false);
}

fn paste_slot_direct_with(slot: usize, restore_focus: bool) {
    let Some(item) = clipboard::snapshot().nth(slot) else {
        eprintln!("hoarder: slot {} is empty", slot + 1);
        return;
    };
    std::thread::spawn(move || match item {
        SlotItem::Entry(e) => paste::paste_text(e.text.to_string(), restore_focus),
        SlotItem::Secret(s) => match secrets::fetch(s.id) {
            Ok(v) => paste::paste_secret(v, restore_focus),
            Err(e) => eprintln!("hoarder: slot secret fetch failed: {e}"),
        },
    });
}

/// One line per row: newlines and tabs collapse to a space, long text is
/// truncated at layout time.
fn preview(item: &Item) -> String {
    match item {
        Item::Entry(e) => e
            .text
            .chars()
            .map(|c| {
                if matches!(c, '\n' | '\r' | '\t') {
                    ' '
                } else {
                    c
                }
            })
            .take(200)
            .collect(),
        Item::Secret(s) => s.label.clone(),
    }
}

impl eframe::App for HoarderApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent: the rounded panel below is the only thing drawn.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        if !self.window_configured {
            platform::configure_window(&*frame);
            self.window_configured = true;
        }
        self.sync_config(&ctx);
        self.sync_snapshot();

        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(&ctx, ev);
        }

        if self.visible {
            let focused = ctx.input(|i| i.viewport().focused);
            let past_grace = self.shown_at.is_none_or(|t| t.elapsed() > FOCUS_GRACE);
            if focused == Some(false) && past_grace {
                eprintln!("hoarder: window lost focus");
                self.hide(&ctx);
            }
        }

        let items = self.items();
        self.selected = self.selected.min(items.len().saturating_sub(1));
        self.handle_keys(&ctx, &items);

        let pal = self.palette(&ctx);
        let frame_style = egui::Frame::new()
            .fill(pal.bg)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: 6,
                bottom: 8,
            });
        egui::CentralPanel::default()
            .frame(frame_style)
            .show(root, |ui| {
                ui.visuals_mut().override_text_color = Some(pal.fg);
                if self.view == View::Settings {
                    match self.settings.ui(ui, &mut self.cfg) {
                        settings::Action::Close => {
                            self.view = View::List;
                            self.focus_search = true;
                        }
                        settings::Action::Quit => crate::quit_now(),
                        settings::Action::None => {}
                    }
                    return;
                }
                self.draw_header(ui, &pal);
                if self.cfg.paste_on_select && !self.accessibility_ok {
                    self.draw_permission_banner(ui, &pal);
                }
                if let Some(i) = self.draw_list(ui, &pal, &items) {
                    self.selected = i;
                    self.paste_item(&ctx, items[i].clone());
                }
            });

        if self.visible {
            // Poll the clipboard/config generations while showing; when
            // hidden, frames only run on request_repaint from the bridge.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}
