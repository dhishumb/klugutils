//! The popup: a search field over three tabs — clips (recent copies),
//! pinned, and secrets. One `eframe::App`; the window stays hidden until
//! a hotkey or tray click arrives on the event channel.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, FontId, Key, Layout, Modifiers, RichText, Sense, Stroke, TextStyle,
    ThemePreference, Ui, ViewportCommand,
};

use crate::color;
use crate::config::{self, Config, Theme};
use crate::platform::{self, MOD_LABEL};
use crate::secrets::{self, SecretRef};
use crate::settings;
use crate::store::{self, Item, Kind, SlotItem, Snapshot};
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

/// One row of the list: a stored item, or a secret (Secrets tab).
#[derive(Clone)]
enum Row {
    Item(Item),
    Secret(SecretRef),
}

/// An image row's thumbnail: decoded off the UI thread, then uploaded.
enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// Mirrors `HoarderApp::visible` for the bridge threads in `main.rs`, which
/// must know whether a frame will run (visible) or whether they have to
/// act without one (hidden).
pub static VISIBLE: AtomicBool = AtomicBool::new(false);

/// After showing, the window reports "unfocused" for a frame or two until
/// the OS makes it key. Don't treat that as the user clicking away.
const FOCUS_GRACE: Duration = Duration::from_millis(1000);
const ROW_HEIGHT: f32 = 22.0;
/// Image rows are taller to fit the thumbnail.
const IMAGE_ROW_HEIGHT: f32 = 34.0;
/// Thumbnail edge in points; decoded at 2× for Retina.
const THUMB_PT: f32 = 28.0;
const THUMB_PX: u32 = 56;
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

    /// Image thumbnails by item id; entries for items that are gone are
    /// dropped when the snapshot changes.
    thumbs: HashMap<u64, Thumb>,
    /// Decode requests to the one thumbnail worker thread (one decode
    /// at a time: a list of large screenshots must not decode all at once).
    thumb_req: Sender<(u64, Kind)>,
    thumb_rx: Receiver<(u64, Option<egui::ColorImage>)>,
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
        let (thumb_tx, thumb_rx) = mpsc::channel::<(u64, Option<egui::ColorImage>)>();
        let (thumb_req, thumb_work) = mpsc::channel::<(u64, Kind)>();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                for (id, kind) in thumb_work {
                    let img = decode_thumb(&kind);
                    if img.is_none() {
                        eprintln!("hoarder: thumbnail for #{id} unavailable");
                    }
                    if thumb_tx.send((id, img)).is_err() {
                        break;
                    }
                    repaint.request_repaint();
                }
            })
            .expect("spawn thumbnail thread");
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
            thumbs: HashMap::new(),
            thumb_req,
            thumb_rx,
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
        let g = store::generation();
        if g != self.snap_gen {
            self.snap_gen = g;
            let s = store::snapshot();
            if s != self.snap {
                self.snap = s;
                let live: std::collections::HashSet<u64> =
                    self.snap.items.iter().map(|i| i.id).collect();
                self.thumbs.retain(|id, _| live.contains(id));
            }
        }
    }

    /// Upload thumbnails the decoder threads have finished.
    fn receive_thumbs(&mut self, ctx: &egui::Context) {
        while let Ok((id, img)) = self.thumb_rx.try_recv() {
            if !self.thumbs.contains_key(&id) {
                continue; // the item went away meanwhile
            }
            let t = match img {
                Some(img) => Thumb::Ready(ctx.load_texture(
                    format!("thumb-{id}"),
                    img,
                    egui::TextureOptions::LINEAR,
                )),
                None => Thumb::Failed,
            };
            self.thumbs.insert(id, t);
        }
    }

    /// The thumbnail for an image item, starting its decode on first use.
    fn thumb(&mut self, item: &Item) -> Option<egui::TextureHandle> {
        match self.thumbs.get(&item.id) {
            Some(Thumb::Ready(t)) => return Some(t.clone()),
            Some(_) => return None,
            None => {}
        }
        let queued = self.thumb_req.send((item.id, item.kind.clone())).is_ok();
        self.thumbs.insert(
            item.id,
            if queued {
                Thumb::Loading
            } else {
                Thumb::Failed
            },
        );
        None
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
    fn paste_item(&mut self, ctx: &egui::Context, row: Row) {
        self.hide(ctx);
        std::thread::spawn(move || match row {
            Row::Item(item) => paste::paste_item(item, true),
            Row::Secret(s) => match secrets::fetch(s.id) {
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

    fn items(&self) -> Vec<Row> {
        let q = match self.mode {
            Mode::Search => self.query.trim().to_lowercase(),
            Mode::SaveSecret { .. } | Mode::Rename { .. } => String::new(),
        };
        let matches = |t: &str| q.is_empty() || t.to_lowercase().contains(&q);
        // Text content, labels and file basenames are searchable.
        let item_matches = |e: &Item| {
            e.label.as_deref().is_some_and(matches)
                || match &e.kind {
                    Kind::Text(t) => matches(t),
                    Kind::Files(f) => {
                        q.is_empty() || store::basenames(f).iter().any(|b| matches(b))
                    }
                    Kind::Image { .. } => q.is_empty(),
                }
        };
        match self.tab {
            Tab::Clips => self
                .snap
                .unpinned()
                .filter(|e| item_matches(e))
                .cloned()
                .map(Row::Item)
                .collect(),
            Tab::Pinned => self
                .snap
                .pinned()
                .filter(|e| item_matches(e))
                .cloned()
                .map(Row::Item)
                .collect(),
            Tab::Secrets => self
                .snap
                .secrets
                .iter()
                .filter(|s| matches(&s.label))
                .cloned()
                .map(Row::Secret)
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

    fn handle_keys(&mut self, ctx: &egui::Context, items: &[Row]) {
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
                && let Some(Row::Item(e)) = items.get(self.selected)
            {
                store::toggle_pin(e.id);
            }
            if consume(cmd, Key::E) {
                match items.get(self.selected) {
                    Some(Row::Item(e)) if matches!(e.kind, Kind::Text(_)) => {
                        self.mode = Mode::SaveSecret { entry_id: e.id };
                        self.query.clear();
                        self.focus_search = true;
                    }
                    _ => eprintln!("hoarder: nothing to save as secret (only text can be)"),
                }
            }
            if consume(cmd, Key::Backspace) || consume(cmd, Key::Delete) {
                match items.get(self.selected) {
                    Some(Row::Item(e)) => {
                        store::delete_entry(e.id);
                    }
                    Some(Row::Secret(s)) => store::delete_secret(s.id),
                    None => {}
                }
            }
            if consume(cmd, Key::Comma) {
                self.view = View::Settings;
            }
            // ⌘L: name the highlighted item (secrets: rename).
            if consume(cmd, Key::L) {
                match items.get(self.selected) {
                    Some(Row::Item(e)) => {
                        self.mode = Mode::Rename {
                            id: e.id,
                            is_secret: false,
                        };
                        self.query = e.label.clone().unwrap_or_default();
                        self.focus_search = true;
                    }
                    Some(Row::Secret(r)) => {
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
                        Some(Row::Item(e)) => {
                            if self.tab == Tab::Clips {
                                store::toggle_pin(e.id);
                            }
                            store::assign_slot(e.id, slot);
                        }
                        Some(Row::Secret(r)) => {
                            store::assign_slot(r.id, slot);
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
                    if !label.is_empty() && store::save_as_secret(entry_id, label) {
                        self.mode = Mode::Search;
                        self.query.clear();
                        self.hide(ctx);
                    }
                }
                Mode::Rename { id, is_secret } => {
                    let label = self.query.trim().to_string();
                    let ok = if is_secret {
                        store::rename_secret(id, label)
                    } else {
                        store::set_label(id, Some(label))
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

    fn draw_list(&mut self, ui: &mut Ui, pal: &Palette, items: &[Row]) -> Option<usize> {
        if items.is_empty() {
            let total = match self.tab {
                Tab::Clips => self.snap.unpinned().count(),
                Tab::Pinned => self.snap.pinned().count(),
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
                    let image = match item {
                        Row::Item(it) if matches!(it.kind, Kind::Image { .. }) => Some(it),
                        _ => None,
                    };
                    let height = if image.is_some() {
                        IMAGE_ROW_HEIGHT
                    } else {
                        ROW_HEIGHT
                    };
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), height),
                        Sense::click(),
                    );
                    if selected {
                        ui.painter().rect_filled(rect, 4.0, pal.selection);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 4.0, pal.hover);
                    }
                    let (label, slot, glyph) = match item {
                        Row::Item(e) => (e.label.as_deref(), e.slot, Some(e.kind.glyph())),
                        Row::Secret(r) => (None, r.slot, None),
                    };
                    let mut left = rect.left() + 6.0;
                    if let Some(g) = glyph {
                        ui.painter().text(
                            egui::pos2(left, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            g,
                            // Hack (egui's monospace font) has ¶ ▣ ▤; the
                            // proportional family has no ▤.
                            FontId::monospace(12.0),
                            pal.dim,
                        );
                        left += 16.0;
                    }
                    if let Some(it) = image {
                        let cell = egui::Rect::from_min_size(
                            egui::pos2(left, rect.center().y - THUMB_PT / 2.0),
                            egui::vec2(THUMB_PT, THUMB_PT),
                        );
                        if let Some(tex) = self.thumb(it) {
                            let sz = tex.size_vec2();
                            let scale = THUMB_PT / sz.x.max(sz.y).max(1.0);
                            let fit = egui::Rect::from_center_size(cell.center(), sz * scale);
                            ui.painter().image(
                                tex.id(),
                                fit,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().rect_stroke(
                                cell,
                                3.0,
                                Stroke::new(1.0, pal.border),
                                egui::StrokeKind::Inside,
                            );
                        }
                        left += THUMB_PT + 8.0;
                    }
                    let text_width =
                        rect.right() - 6.0 - left - if slot.is_some() { BADGE_WIDTH } else { 0.0 };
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
                    let pos = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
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
    let Some(item) = store::snapshot().nth(slot) else {
        eprintln!("hoarder: slot {} is empty", slot + 1);
        return;
    };
    std::thread::spawn(move || match item {
        SlotItem::Item(e) => paste::paste_item(e, restore_focus),
        SlotItem::Secret(s) => match secrets::fetch(s.id) {
            Ok(v) => paste::paste_secret(v, restore_focus),
            Err(e) => eprintln!("hoarder: slot secret fetch failed: {e}"),
        },
    });
}

/// One line per row: newlines and tabs collapse to a space, long text is
/// truncated at layout time. Files show their basenames, images their size.
fn preview(row: &Row) -> String {
    match row {
        Row::Item(e) => match &e.kind {
            Kind::Text(t) => t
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
            Kind::Image { w, h, .. } => format!("{w}×{h} image"),
            Kind::Files(f) => store::basenames(f).join(", "),
        },
        Row::Secret(s) => s.label.clone(),
    }
}

/// Decode an image item's blob into a thumbnail at most `THUMB_PX` on a side.
fn decode_thumb(kind: &Kind) -> Option<egui::ColorImage> {
    let png = store::read_blob(kind).ok()?;
    let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?;
    let rgba = img.thumbnail(THUMB_PX, THUMB_PX).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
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
        self.receive_thumbs(&ctx);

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
