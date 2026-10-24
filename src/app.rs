//! The panel: a centred, Spotlight-like palette — a 44 pt header with the
//! search field and the `TEXT · MEDIA · PINNED · SECRETS` tabs, 30 pt rows, and a
//! 24 pt key-hint footer. It resizes to the rows it shows. One
//! `eframe::App`; the window stays hidden until a hotkey or `pluck show`
//! arrives on the event channel.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, TextStyle,
    ThemePreference, Ui, UiBuilder, ViewportCommand,
};

use crate::color;
use crate::config::{self, Config, Theme};
use crate::platform::{self, MOD_LABEL, MonitorRect};
use crate::secrets::SecretRef;
use crate::store::{self, Item, Kind, SlotItem, Snapshot};
use crate::{Event, focus, paste};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// Text items, pinned and not, newest first; pinned ones are marked.
    Text,
    /// Images and files (documents, folders), newest first; pinned marked.
    Media,
    /// Pinned items of every kind.
    Pinned,
    Secrets,
}

impl Tab {
    const TABS: [Tab; 4] = [Tab::Text, Tab::Media, Tab::Pinned, Tab::Secrets];

    fn label(self) -> &'static str {
        match self {
            Tab::Text => "TEXT",
            Tab::Media => "MEDIA",
            Tab::Pinned => "PINNED",
            Tab::Secrets => "SECRETS",
        }
    }

    fn next(self) -> Tab {
        match self {
            Tab::Text => Tab::Media,
            Tab::Media => Tab::Pinned,
            Tab::Pinned => Tab::Secrets,
            Tab::Secrets => Tab::Text,
        }
    }

    fn prev(self) -> Tab {
        match self {
            Tab::Text => Tab::Secrets,
            Tab::Media => Tab::Text,
            Tab::Pinned => Tab::Media,
            Tab::Secrets => Tab::Pinned,
        }
    }

    fn index(self) -> u8 {
        match self {
            Tab::Text => 0,
            Tab::Media => 1,
            Tab::Pinned => 2,
            Tab::Secrets => 3,
        }
    }

    fn from_index(i: u8) -> Tab {
        match i {
            1 => Tab::Media,
            2 => Tab::Pinned,
            3 => Tab::Secrets,
            _ => Tab::Text,
        }
    }

    /// Does this tab list `item`? (Secrets lists none; they are not items.)
    fn lists(self, item: &Item) -> bool {
        match self {
            Tab::Text => !item.kind.is_media(),
            Tab::Media => item.kind.is_media(),
            Tab::Pinned => item.pinned,
            Tab::Secrets => false,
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

/// Mirrors `PluckApp::visible` for the hotkey and socket threads in
/// `main.rs`, which must know whether a frame will run (visible) or
/// whether they have to act without one (hidden).
pub static VISIBLE: AtomicBool = AtomicBool::new(false);

/// The current tab (`Tab::index`), so the native show path can size the
/// window for the rows the next frame will draw.
static TAB: AtomicU8 = AtomicU8::new(0);

/// Rows the panel will show when it next opens: every item of the current
/// tab (the search is cleared on show), at most `panel_rows`. Safe from
/// any thread.
pub fn rows_on_show(panel_rows: usize) -> usize {
    let c = store::counts();
    let n = match Tab::from_index(TAB.load(Ordering::Relaxed)) {
        Tab::Text => c.text,
        Tab::Media => c.media,
        Tab::Pinned => c.pinned,
        Tab::Secrets => c.secrets,
    };
    platform::visible_rows(n, panel_rows)
}

/// After showing, the window reports "unfocused" for a frame or two until
/// the OS makes it key. Don't treat that as the user clicking away.
const FOCUS_GRACE: Duration = Duration::from_millis(1000);
const HEADER_HEIGHT: f32 = platform::PANEL_HEADER as f32;
const ROW_HEIGHT: f32 = platform::PANEL_ROW as f32;
const FOOTER_HEIGHT: f32 = platform::PANEL_FOOTER as f32;
/// Left/right padding inside the panel.
const PAD: f32 = 12.0;
/// Thumbnail edge in points; decoded at 2× for Retina.
const THUMB_PT: f32 = 24.0;
const THUMB_PX: u32 = 48;
const TABS_WIDTH: f32 = 236.0;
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

pub struct PluckApp {
    rx: Receiver<Event>,

    visible: bool,
    shown_at: Option<Instant>,
    window_configured: bool,
    /// Can we synthesize the paste keystroke? Re-checked on every show so
    /// the footer hint clears as soon as the grant lands (no restart).
    accessibility_ok: bool,
    /// The monitor the panel opened on (under the cursor at show time).
    /// Resizes re-centre on it, so moving the mouse while typing never
    /// makes the panel jump screens.
    monitor: Option<MonitorRect>,
    /// (width, rows) the viewport was last sized for.
    applied: Option<(u32, usize)>,

    tab: Tab,
    mode: Mode,
    query: String,
    selected: usize,
    scroll_to_selected: bool,
    focus_search: bool,

    snap: Snapshot,
    snap_gen: u64,
    cfg: Config,
    cfg_gen: u64,
    theme_pref: Option<ThemePreference>,

    /// Image thumbnails by item id; entries for items that are gone are
    /// dropped when the snapshot changes.
    thumbs: HashMap<u64, Thumb>,
    /// Decode requests to the one thumbnail worker thread (one decode
    /// at a time: a list of large screenshots must not decode all at once).
    thumb_req: Sender<(u64, Kind)>,
    thumb_rx: Receiver<(u64, Option<egui::ColorImage>)>,
}

impl PluckApp {
    pub fn new(ctx: &egui::Context, rx: Receiver<Event>) -> Self {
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
        install_symbol_font(ctx);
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
                        say!("thumbnail for #{id} unavailable");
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
            visible: false,
            accessibility_ok: platform::accessibility_trusted(false),
            shown_at: None,
            window_configured: false,
            monitor: None,
            applied: None,
            tab: Tab::Text,
            mode: Mode::Search,
            query: String::new(),
            selected: 0,
            scroll_to_selected: false,
            focus_search: false,
            snap: Snapshot::default(),
            snap_gen: u64::MAX,
            cfg_gen: config::generation(),
            cfg,
            theme_pref: None,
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

    /// Rows the panel should have room for right now.
    fn wanted_rows(&self, items: usize) -> usize {
        platform::visible_rows(items, self.cfg.panel_rows)
    }

    /// Size the viewport for `rows` rows and centre it on the monitor it
    /// opened on: `InnerSize` first, then the position (on macOS a resize
    /// keeps the bottom edge, so the top must be put back).
    fn reposition(&mut self, ctx: &egui::Context, rows: usize) {
        self.applied = Some((self.cfg.panel_width, rows));
        let Some(m) = self.monitor else {
            return;
        };
        let (pos, size) =
            platform::panel_viewport_frame(m, &self.cfg, rows, ctx.pixels_per_point());
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    }

    /// Resize when the filtered row count (or the width) changed.
    fn fit_to_content(&mut self, ctx: &egui::Context, items: usize) {
        let rows = self.wanted_rows(items);
        if self.visible && self.applied != Some((self.cfg.panel_width, rows)) {
            self.reposition(ctx, rows);
        }
    }

    fn show(&mut self, ctx: &egui::Context) {
        // Snapshot the frontmost app BEFORE we take focus, so paste can
        // hand focus back to it.
        focus::capture_prev_app();
        self.accessibility_ok = platform::accessibility_trusted(false);
        self.query.clear();
        self.selected = 0;
        self.mode = Mode::Search;
        self.scroll_to_selected = true;
        self.focus_search = true;
        self.monitor = platform::cursor_monitor();
        let rows = self.wanted_rows(self.items().len());
        self.reposition(ctx, rows);
        say!("panel shown ({rows} rows)");
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.visible = true;
        VISIBLE.store(true, Ordering::Release);
        self.shown_at = Some(Instant::now());
    }

    fn hide(&mut self, ctx: &egui::Context) {
        if self.visible {
            say!("panel hidden");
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
            // The Settings window is its own process (main::open_settings
            // has already spawned it); just get out of its way.
            Event::ShowSettings => self.hide(ctx),
            Event::PasteSlot(n) => self.paste_slot(ctx, n),
            // Handled on the hotkey thread (main::dispatch); never queued.
            Event::Copy => {}
        }
    }

    // ───────────────────────── actions ─────────────────────────

    /// Hide, give focus back to the app that had it, and paste on a
    /// worker thread (keychain fetch + clipboard write + key synth).
    fn paste_item(&mut self, ctx: &egui::Context, row: Row) {
        self.hide(ctx);
        std::thread::spawn(move || match row {
            Row::Item(item) => paste::paste_item(item, true),
            Row::Secret(s) => match store::fetch_secret(&s) {
                Ok(v) => paste::paste_secret(v, true),
                Err(e) => say!("secret fetch failed: {e}"),
            },
        });
    }

    /// A slot hotkey while the panel is open: close it, hand focus back,
    /// then paste. (When the panel is hidden the hotkey thread calls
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
            Tab::Text | Tab::Media | Tab::Pinned => self
                .snap
                .items
                .iter()
                .filter(|e| self.tab.lists(e) && item_matches(e))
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
            TAB.store(tab.index(), Ordering::Relaxed);
            self.selected = 0;
            self.scroll_to_selected = true;
        }
        self.focus_search = true;
    }

    fn handle_keys(&mut self, ctx: &egui::Context, items: &[Row]) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        // Control, not ⌘: plyterm and friends use ⌘-hold chords, and the
        // panel's keys should never collide with those habits.
        let cmd = Modifiers::CTRL;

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
                    _ => say!("nothing to save as secret (only text can be)"),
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
                self.hide(ctx);
                crate::open_settings();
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
            // ⌘1–⌘9: give the highlighted item that slot hotkey. An
            // unpinned item is pinned first, so the slot survives history
            // eviction.
            for (key, slot) in DIGIT_KEYS {
                if consume(cmd, key) {
                    match items.get(self.selected) {
                        Some(Row::Item(e)) => {
                            if !e.pinned {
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

    /// 44 pt: the search field, then the tabs at the right.
    fn draw_header(&mut self, ui: &mut Ui, pal: &Palette) {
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
            .font(FontId::proportional(15.0))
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
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, tab) in Tab::TABS.iter().rev().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("·").size(10.5).color(pal.dim));
                }
                let active = *tab == self.tab;
                let color = if active { pal.fg } else { pal.dim };
                let r = ui.add(
                    egui::Label::new(RichText::new(tab.label()).size(10.5).color(color))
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
            if self.cfg.capture_paused {
                ui.add_space(6.0);
                ui.label(RichText::new("paused").size(10.0).color(pal.dim));
            }
        });
    }

    /// 24 pt: key hints, or — while the paste keystroke would be dropped
    /// for want of the Accessibility grant — how to paste and a click
    /// target that opens the right System Settings pane.
    fn draw_footer(&mut self, ui: &mut Ui, pal: &Palette) {
        let needs_ax = self.cfg.paste_on_select && !self.accessibility_ok;
        if needs_ax && matches!(self.mode, Mode::Search) {
            let r = ui
                .add(
                    egui::Label::new(
                        RichText::new("⌘v to paste · click to enable Accessibility")
                            .size(11.0)
                            .color(pal.accent),
                    )
                    .sense(Sense::click())
                    .selectable(false),
                )
                .on_hover_text(format!(
                    "Selecting copies the item and returns you to your app. With Accessibility \
                     access {} pastes it for you.",
                    crate::brand::APP_NAME
                ));
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                platform::open_accessibility_settings();
                platform::accessibility_trusted(true);
            }
            return;
        }
        let m = MOD_LABEL;
        let text = match self.mode {
            Mode::Search => {
                let enter = if self.cfg.paste_on_select {
                    "paste"
                } else {
                    "copy"
                };
                format!("↵ {enter}   {m}p pin   {m}e secret   {m}, settings   esc")
            }
            Mode::SaveSecret { .. } | Mode::Rename { .. } => "↵ save   esc cancel".to_string(),
        };
        ui.label(RichText::new(text).size(11.0).color(pal.dim));
    }

    fn draw_list(&mut self, ui: &mut Ui, pal: &Palette, items: &[Row]) -> Option<usize> {
        if items.is_empty() {
            let total = match self.tab {
                Tab::Secrets => self.snap.secrets.len(),
                tab => self.snap.items.iter().filter(|e| tab.lists(e)).count(),
            };
            let msg = match (self.tab, total) {
                (Tab::Text, 0) => "No text copied yet.".to_string(),
                (Tab::Media, 0) => {
                    "No images or files yet. Copy one in Finder or any app.".to_string()
                }
                (Tab::Pinned, 0) => {
                    format!("No pinned items. Select one and press {MOD_LABEL}p.")
                }
                (Tab::Secrets, 0) => {
                    format!("No secrets. Select a text item and press {MOD_LABEL}e.")
                }
                _ => "No matches.".to_string(),
            };
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ROW_HEIGHT),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| ui.label(RichText::new(msg).color(pal.dim)),
            );
            return None;
        }

        let mut clicked = None;
        let font = FontId::proportional(13.0);
        let mark_pinned = matches!(self.tab, Tab::Text | Tab::Media);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, item) in items.iter().enumerate() {
                    let selected = i == self.selected;
                    let image = match item {
                        Row::Item(it) if matches!(it.kind, Kind::Image { .. }) => Some(it),
                        _ => None,
                    };
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        Sense::click(),
                    );
                    let bg = rect.shrink2(egui::vec2(6.0, 2.0));
                    if selected {
                        ui.painter().rect_filled(bg, 6.0, pal.selection);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(bg, 6.0, pal.hover);
                    }
                    let (label, slot, glyph, pinned) = match item {
                        Row::Item(e) => {
                            (e.label.as_deref(), e.slot, Some(e.kind.glyph()), e.pinned)
                        }
                        Row::Secret(r) => (None, r.slot, None, false),
                    };
                    let cy = rect.center().y;
                    // Pin marker column (TEXT and MEDIA tabs).
                    if mark_pinned && pinned {
                        ui.painter().circle_filled(
                            egui::pos2(rect.left() + PAD + 3.0, cy),
                            3.0,
                            pal.accent,
                        );
                    }
                    let mut left = rect.left() + PAD + 12.0;
                    if let Some(g) = glyph {
                        ui.painter().text(
                            egui::pos2(left, cy),
                            egui::Align2::LEFT_CENTER,
                            g,
                            // Hack (egui's monospace font) has ¶ ▣ ▤; the
                            // proportional family has no ▤.
                            FontId::monospace(12.0),
                            pal.dim,
                        );
                        left += 18.0;
                    }
                    if let Some(it) = image {
                        let cell = egui::Rect::from_min_size(
                            egui::pos2(left, cy - THUMB_PT / 2.0),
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
                        rect.right() - PAD - left - if slot.is_some() { BADGE_WIDTH } else { 0.0 };
                    let mut job = LayoutJob {
                        wrap: TextWrapping::truncate_at_width(text_width.max(10.0)),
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
                    let pos = egui::pos2(left, cy - galley.size().y / 2.0);
                    ui.painter().galley(pos, galley, pal.fg);
                    if let Some(n) = slot {
                        ui.painter().text(
                            egui::pos2(rect.right() - PAD, cy),
                            egui::Align2::RIGHT_CENTER,
                            platform::accel_label(&format!("{}+{n}", self.cfg.slot_modifier)),
                            FontId::proportional(10.5),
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

/// Slot hotkeys (⌃⇧1–9 by default) paste without the panel: slot 1 is the first
/// pinned item, then recent clips, then secrets. Safe from any thread.
/// Add the system's Apple Symbols font as a fallback to both families,
/// for the `⌃ ⌘ ⌥ ⌫ ⏎` glyphs egui's own fonts lack. The panel and the
/// Settings window both call it.
pub fn install_symbol_font(ctx: &egui::Context) {
    let Some(bytes) = platform::symbol_font() else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symbols".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("symbols".into());
    }
    ctx.set_fonts(fonts);
}

pub fn paste_slot_direct(slot: usize) {
    paste_slot_direct_with(slot, false);
}

fn paste_slot_direct_with(slot: usize, restore_focus: bool) {
    let Some(item) = store::snapshot().nth(slot) else {
        say!("slot {} is empty", slot + 1);
        return;
    };
    std::thread::spawn(move || match item {
        SlotItem::Item(e) => paste::paste_item(e, restore_focus),
        SlotItem::Secret(s) => match store::fetch_secret(&s) {
            Ok(v) => paste::paste_secret(v, restore_focus),
            Err(e) => say!("slot secret fetch failed: {e}"),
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

impl eframe::App for PluckApp {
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
                say!("window lost focus");
                self.hide(&ctx);
            }
        }

        let items = self.items();
        self.selected = self.selected.min(items.len().saturating_sub(1));
        self.handle_keys(&ctx, &items);
        // Keys can change what the list shows (tab, mode, Settings).
        let items = if self.visible { self.items() } else { items };
        self.selected = self.selected.min(items.len().saturating_sub(1));
        self.fit_to_content(&ctx, items.len());

        let pal = self.palette(&ctx);
        let frame_style = egui::Frame::new()
            .fill(pal.bg)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(10.0)
            .inner_margin(0);
        egui::CentralPanel::default()
            .frame(frame_style)
            .show(root, |ui| {
                ui.visuals_mut().override_text_color = Some(pal.fg);
                let full = ui.max_rect();
                let header = Rect::from_min_size(full.min, egui::vec2(full.width(), HEADER_HEIGHT));
                let footer = Rect::from_min_max(
                    egui::pos2(full.left(), full.bottom() - FOOTER_HEIGHT),
                    full.max,
                );
                let list = Rect::from_min_max(
                    egui::pos2(full.left(), header.bottom()),
                    egui::pos2(full.right(), footer.top()),
                );
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(header.shrink2(egui::vec2(PAD, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| self.draw_header(ui, &pal),
                );
                ui.painter().hline(
                    header.x_range(),
                    header.bottom() - 0.5,
                    Stroke::new(1.0, pal.border),
                );
                let clicked = ui
                    .scope_builder(UiBuilder::new().max_rect(list), |ui| {
                        self.draw_list(ui, &pal, &items)
                    })
                    .inner;
                ui.painter().hline(
                    footer.x_range(),
                    footer.top() + 0.5,
                    Stroke::new(1.0, pal.border),
                );
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(footer.shrink2(egui::vec2(PAD, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| self.draw_footer(ui, &pal),
                );
                if let Some(i) = clicked {
                    self.selected = i;
                    self.paste_item(&ctx, items[i].clone());
                }
            });

        if self.visible {
            // Poll the clipboard/config generations while showing; when
            // hidden, frames only run on request_repaint from main::dispatch.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::SystemTime;

    fn item(kind: Kind, pinned: bool) -> Item {
        Item {
            id: 1,
            kind,
            captured_at: SystemTime::UNIX_EPOCH,
            label: None,
            slot: None,
            pinned,
        }
    }

    #[test]
    fn tabs_split_text_from_media_and_round_trip_their_index() {
        let text = item(Kind::Text(Arc::from("hi")), false);
        let files = item(Kind::Files(vec![PathBuf::from("/a")]), true);
        let image = item(
            Kind::Image {
                w: 1,
                h: 1,
                png: PathBuf::from("blobs/1.png"),
                len: 1,
                hash: 1,
            },
            false,
        );
        assert!(Tab::Text.lists(&text) && !Tab::Text.lists(&files) && !Tab::Text.lists(&image));
        assert!(!Tab::Media.lists(&text) && Tab::Media.lists(&files) && Tab::Media.lists(&image));
        assert!(Tab::Pinned.lists(&files) && !Tab::Pinned.lists(&text));
        assert!(!Tab::Secrets.lists(&files));
        for t in Tab::TABS {
            assert_eq!(Tab::from_index(t.index()), t);
        }
        let mut t = Tab::Text;
        for _ in 0..Tab::TABS.len() {
            assert_eq!(t.next().prev(), t);
            t = t.next();
        }
        assert_eq!(t, Tab::Text);
    }
}
