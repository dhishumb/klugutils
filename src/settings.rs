//! The in-panel Settings view. Every change is written to config.json
//! immediately ("saves as you type"); the app picks it up through
//! `config::generation()`. Global hotkeys are re-registered when a hotkey
//! field is left (focus moves on, Enter, or Done) after an edit.

use egui::{Align, Layout, RichText, Ui};

use crate::config::{self, Config, Theme};
use crate::platform::MOD_LABEL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
    Quit,
    /// A hotkey field was edited and then left: re-register the global
    /// hotkeys from the config.
    HotkeysChanged,
}

#[derive(Default)]
pub struct Panel {
    /// A hotkey field changed since the hotkeys were last applied.
    hotkeys_dirty: bool,
}

impl Panel {
    /// Draw the panel. `cfg` is the app's cached copy; edits are applied
    /// to it and persisted through `config::update` in the same frame so
    /// the live panel (size, theme) follows without a round trip.
    pub fn ui(&mut self, ui: &mut Ui, cfg: &mut Config) -> Action {
        let mut action = Action::None;
        let dim = ui.visuals().weak_text_color();

        ui.horizontal(|ui| {
            ui.label(RichText::new("SETTINGS").size(11.0).strong().color(dim));
            ui.label(RichText::new("saves as you type").size(10.0).color(dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Done").clicked() {
                    action = Action::Close;
                }
            });
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;

                section(ui, "Appearance");
                let mut follow = cfg.theme == Theme::Auto;
                if ui
                    .checkbox(&mut follow, "Follow system theme")
                    .on_hover_text("Adapts to the OS light/dark mode. Turn off to use custom colors.")
                    .changed()
                {
                    cfg.theme = if follow { Theme::Auto } else { Theme::Custom };
                    let t = cfg.theme;
                    config::update(|c| c.theme = t);
                }
                if cfg.theme == Theme::Custom {
                    if text_row(ui, "Background", &mut cfg.background_color, "rgba(28,28,30,0.85) · #1e1e1e") {
                        let v = cfg.background_color.clone();
                        config::update(|c| c.background_color = v);
                    }
                    if text_row(ui, "Text color", &mut cfg.text_color, "#f0f0f0 · white") {
                        let v = cfg.text_color.clone();
                        config::update(|c| c.text_color = v);
                    }
                }

                section(ui, "Layout");
                let mut w = cfg.panel_width as i64;
                if number_row(ui, "Width (pt)", &mut w, 360, 1200, "Panel width. Applies immediately.") {
                    cfg.panel_width = w as u32;
                    config::update(|c| c.panel_width = w as u32);
                }
                let mut rows = cfg.panel_rows as i64;
                if number_row(
                    ui,
                    "Rows",
                    &mut rows,
                    3,
                    20,
                    "Most rows the panel shows before it scrolls; it shrinks when fewer items match.",
                ) {
                    cfg.panel_rows = rows as usize;
                    config::update(|c| c.panel_rows = rows as usize);
                }

                section(ui, "Paste");
                if ui
                    .checkbox(&mut cfg.paste_on_select, "Paste on select (send the paste keystroke)")
                    .on_hover_text(
                        "On: Enter / click / slot hotkey pastes into the app you came from (needs \
                         Accessibility permission on macOS; without it the item is copied and you \
                         press ⌘v). Off: the item goes to the clipboard and you paste yourself.",
                    )
                    .changed()
                {
                    let v = cfg.paste_on_select;
                    config::update(|c| c.paste_on_select = v);
                }

                section(ui, "Capture");
                if ui
                    .checkbox(&mut cfg.trim_newlines, "Trim surrounding line breaks")
                    .on_hover_text(
                        "Drop newlines at the start and end of a copied item, so a whole-line \
                         terminal selection doesn't paste with an extra Enter. Lines inside the \
                         item are kept. Also applied when selecting older items.",
                    )
                    .changed()
                {
                    let v = cfg.trim_newlines;
                    config::update(|c| c.trim_newlines = v);
                }
                let mut hs = cfg.history_size as i64;
                if number_row(ui, "History size", &mut hs, 1, 1000, "Number of clipboard items to remember (FIFO).") {
                    cfg.history_size = hs as usize;
                    config::update(|c| c.history_size = hs as usize);
                }
                let mut kb = (cfg.max_entry_bytes / 1024) as i64;
                if number_row(
                    ui,
                    "Max item size (KB)",
                    &mut kb,
                    1,
                    64 * 1024,
                    "Copies larger than this are not recorded. Bounds memory use: at worst history is size × this.",
                ) {
                    let bytes = kb as usize * 1024;
                    cfg.max_entry_bytes = bytes;
                    config::update(|c| c.max_entry_bytes = bytes);
                }
                if ui
                    .checkbox(&mut cfg.capture_paused, "Pause capture")
                    .on_hover_text("Stop recording new clipboard items.")
                    .changed()
                {
                    let v = cfg.capture_paused;
                    config::update(|c| c.capture_paused = v);
                }
                if ui
                    .checkbox(&mut cfg.persist_history, "Persist history across restarts")
                    .on_hover_text("Save clipboard history to disk. Disable for privacy — recent items stay in memory only.")
                    .changed()
                {
                    let v = cfg.persist_history;
                    config::update(|c| c.persist_history = v);
                    if !v {
                        crate::store::clear_persisted_history();
                    }
                }
                if ui
                    .checkbox(&mut cfg.skip_sensitive_clipboard, "Skip password-manager copies")
                    .on_hover_text(
                        "Don't capture items tagged sensitive by 1Password, Bitwarden, Keychain Access, etc. \
                         (org.nspasteboard.ConcealedType / TransientType / AutoGeneratedType). macOS only.",
                    )
                    .changed()
                {
                    let v = cfg.skip_sensitive_clipboard;
                    config::update(|c| c.skip_sensitive_clipboard = v);
                }

                section(ui, "Startup");
                if ui
                    .checkbox(&mut cfg.autostart, "Launch at login")
                    .on_hover_text("Open Hoarder automatically when you log in.")
                    .changed()
                {
                    let v = cfg.autostart;
                    config::update(|c| c.autostart = v);
                    crate::autostart::apply(v);
                }

                section(ui, "Keybinds");
                let mut left = false;
                let (changed, l) = hotkey_row(ui, "Toggle panel", &mut cfg.toggle_hotkey, "Ctrl+Shift+v · Ctrl+Space · CmdOrCtrl+Shift+v");
                left |= l;
                if changed {
                    self.hotkeys_dirty = true;
                    let v = cfg.toggle_hotkey.clone();
                    config::update(|c| c.toggle_hotkey = v);
                }
                let (changed, l) = hotkey_row(ui, "Copy", &mut cfg.copy_hotkey, "Ctrl+Shift+c  (sends the OS copy keystroke)");
                left |= l;
                if changed {
                    self.hotkeys_dirty = true;
                    let v = cfg.copy_hotkey.clone();
                    config::update(|c| c.copy_hotkey = v);
                }
                let (changed, l) = hotkey_row(ui, "Slot modifier", &mut cfg.slot_modifier, "Ctrl+Shift · CmdOrCtrl+Shift  (+1…9 selects a slot)");
                left |= l;
                if changed {
                    self.hotkeys_dirty = true;
                    let v = cfg.slot_modifier.clone();
                    config::update(|c| c.slot_modifier = v);
                }
                if left && self.hotkeys_dirty {
                    self.hotkeys_dirty = false;
                    action = Action::HotkeysChanged;
                }
                ui.label(RichText::new("Global keys apply when you leave the field.").size(10.0).color(dim));
                ui.label(
                    RichText::new(format!(
                        "In the panel: {MOD_LABEL}p pin · {MOD_LABEL}e save as secret · {MOD_LABEL}l name · \
                         {MOD_LABEL}1–9 assign slot · {MOD_LABEL}⌫ delete · {MOD_LABEL}, settings · Tab switch tabs"
                    ))
                    .size(10.0)
                    .color(dim),
                );

                if let Some(p) = config::path() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("Config: {}", p.display())).size(10.0).color(dim));
                }

                ui.add_space(10.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let quit = egui::Button::new(RichText::new("Quit Hoarder").color(egui::Color32::from_rgb(230, 90, 90)));
                    if ui.add(quit).clicked() {
                        action = Action::Quit;
                    }
                });
            });

        action
    }

    /// Settings is closing (Done / Esc): whether a hotkey edit is still
    /// waiting to be applied.
    pub fn take_pending_hotkeys(&mut self) -> bool {
        std::mem::take(&mut self.hotkeys_dirty)
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .size(10.0)
            .strong()
            .color(ui.visuals().weak_text_color()),
    );
}

/// Label + single-line text field. Returns true when the text changed.
fn text_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 18.0], egui::Label::new(label));
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .changed()
    })
    .inner
}

/// `text_row` for an accelerator: (changed, the field lost focus).
fn hotkey_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> (bool, bool) {
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 18.0], egui::Label::new(label));
        let r = ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        (r.changed(), r.lost_focus())
    })
    .inner
}

/// Label + drag-value. Returns true when the value changed (already clamped).
fn number_row(ui: &mut Ui, label: &str, value: &mut i64, min: i64, max: i64, hint: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 18.0], egui::Label::new(label));
        let r = ui
            .add(egui::DragValue::new(value).range(min..=max).speed(1.0))
            .on_hover_text(hint);
        r.changed()
    })
    .inner
}
