//! The in-popup Settings view. Every change is written to config.json
//! immediately ("saves as you type"); the app picks it up through
//! `config::generation()`.

use egui::{Align, Layout, RichText, Ui};

use crate::config::{self, Config, Theme};
use crate::platform::MOD_LABEL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
    Quit,
}

#[derive(Default)]
pub struct Panel;

impl Panel {
    /// Draw the panel. `cfg` is the app's cached copy; edits are applied
    /// to it and persisted through `config::update` in the same frame so
    /// the live popup (size, theme) follows without a round trip.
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
                let mut w = cfg.popup_width as i64;
                if number_row(ui, "Width (px)", &mut w, 240, 2000, "Popup width. Applies immediately.") {
                    cfg.popup_width = w as u32;
                    config::update(|c| c.popup_width = w as u32);
                }
                let mut h = cfg.popup_height as i64;
                if number_row(ui, "Height (px)", &mut h, 200, 2000, "Popup height. Applies immediately.") {
                    cfg.popup_height = h as u32;
                    config::update(|c| c.popup_height = h as u32);
                }
                let mut mt = cfg.margin_top as i64;
                if number_row(ui, "Top margin", &mut mt, 0, 200, "Pixels from the top of the screen.") {
                    cfg.margin_top = mt as i32;
                    config::update(|c| c.margin_top = mt as i32);
                }
                let mut mr = cfg.margin_right as i64;
                if number_row(ui, "Right margin", &mut mr, 0, 200, "Pixels from the right edge of the screen.") {
                    cfg.margin_right = mr as i32;
                    config::update(|c| c.margin_right = mr as i32);
                }

                section(ui, "Paste");
                if ui
                    .checkbox(&mut cfg.paste_on_select, "Paste on select (send the paste keystroke)")
                    .on_hover_text(
                        "Off: Enter / click / slot hotkey puts the item on the clipboard and returns \
                         you to your app; press ⌘v (Ctrl+v) to paste. On: Hoarder also sends that \
                         keystroke for you — needs Accessibility permission on macOS.",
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
                        crate::clipboard::clear_persisted_history();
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
                if text_row(ui, "Toggle popup", &mut cfg.toggle_hotkey, "Ctrl+Shift+v · Ctrl+Space · CmdOrCtrl+Shift+v") {
                    let v = cfg.toggle_hotkey.clone();
                    config::update(|c| c.toggle_hotkey = v);
                }
                if text_row(ui, "Copy", &mut cfg.copy_hotkey, "Ctrl+Shift+c  (sends the OS copy keystroke)") {
                    let v = cfg.copy_hotkey.clone();
                    config::update(|c| c.copy_hotkey = v);
                }
                if text_row(ui, "Slot modifier", &mut cfg.slot_modifier, "Ctrl+Shift · CmdOrCtrl+Shift  (+1…9 selects a slot)") {
                    let v = cfg.slot_modifier.clone();
                    config::update(|c| c.slot_modifier = v);
                }
                if text_row(ui, "Quit", &mut cfg.quit_hotkey, "Ctrl+Shift+q") {
                    let v = cfg.quit_hotkey.clone();
                    config::update(|c| c.quit_hotkey = v);
                }
                ui.label(RichText::new("Restart Hoarder to apply changed global keys.").size(10.0).color(dim));
                ui.label(
                    RichText::new(format!(
                        "In the popup: {MOD_LABEL}p pin · {MOD_LABEL}e save as secret · {MOD_LABEL}l name · \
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
