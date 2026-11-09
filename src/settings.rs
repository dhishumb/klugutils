//! The Settings sections (decision 12): General, Capture, Hotkeys and
//! Appearance, drawn by the Settings window (`settings_app.rs`). The
//! Daemon and About sections need the socket and the LaunchAgent, so the
//! window draws those itself.
//!
//! Every change is written to config.json at once (`config::update`,
//! atomic) and reported in `Edits` so the caller can tell the daemon to
//! `Reload`. Hotkey fields are drafts: they are committed (saved and
//! reported as `hotkeys`) when the field is left or Enter is pressed, so
//! the daemon never registers a half-typed chord.

use egui::{RichText, Ui};

use crate::config::{self, Config, Theme};
use crate::platform::MOD_LABEL;

/// What a frame of the sections changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edits {
    /// config.json was saved.
    pub saved: bool,
    /// A hotkey was committed.
    pub hotkeys: bool,
    /// Launch at login was toggled to this value.
    pub launch_at_login: Option<bool>,
}

/// Hotkey drafts: what is in each field while it is being edited.
#[derive(Default)]
pub struct Form {
    toggle: Option<String>,
    menu: Option<String>,
    processes: Option<String>,
    notes: Option<String>,
    tatami: Option<String>,
    containers: Option<String>,
    kludge: Option<String>,
    kludge_profile: Option<String>,
    http: Option<String>,
    http_profile: Option<String>,
    issei: Option<String>,
    artifactory: Option<String>,
    artifactory_url: Option<String>,
    artifactory_repo: Option<String>,
    artifactory_alias: Option<String>,
    copy: Option<String>,
    slot: Option<String>,
}

/// Width of the label column.
const LABEL_W: f32 = 150.0;

pub fn heading(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .size(11.0)
            .strong()
            .color(ui.visuals().weak_text_color()),
    );
    ui.separator();
}

pub fn note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(
        RichText::new(text.into())
            .size(10.5)
            .color(ui.visuals().weak_text_color()),
    );
}

/// General: launch at login, paste on select, trim line breaks.
/// `launch_at_login` is the LaunchAgent's current state, None where it
/// is unsupported.
pub fn general(ui: &mut Ui, cfg: &mut Config, launch_at_login: Option<bool>, e: &mut Edits) {
    heading(ui, "General");
    match launch_at_login {
        Some(mut on) => {
            if ui
                .checkbox(&mut on, "Launch at login")
                .on_hover_text(
                    "Install the LaunchAgent: launchd starts the daemon at login and restarts it \
                     within 5 s if it ever exits. Off removes it; a running daemon keeps running \
                     until you quit it or log out.",
                )
                .changed()
            {
                e.launch_at_login = Some(on);
            }
        }
        None => {
            ui.add_enabled(false, egui::Checkbox::new(&mut false, "Launch at login"));
            note(ui, "Launch at login is not supported on this platform yet.");
        }
    }
    if ui
        .checkbox(&mut cfg.paste_on_select, "Paste on select")
        .on_hover_text(
            "On: Enter / click / slot hotkey pastes into the app you came from (needs \
             Accessibility permission on macOS; without it the item is copied and you \
             press Cmd+v). Off: the item goes to the clipboard and you paste yourself.",
        )
        .changed()
    {
        let v = cfg.paste_on_select;
        save(e, |c| c.paste_on_select = v);
    }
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
        save(e, |c| c.trim_newlines = v);
    }
}

/// Capture: history size, text and image caps, skip sensitive, pause,
/// persist.
pub fn capture(ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
    heading(ui, "Capture");
    let mut hs = cfg.history_size as i64;
    if number_row(
        ui,
        "History size",
        &mut hs,
        1,
        1000,
        "Unpinned items to remember (oldest go first). Pinned items don't count.",
    ) {
        cfg.history_size = hs as usize;
        save(e, |c| c.history_size = hs as usize);
    }
    let mut kb = (cfg.max_entry_bytes / 1024) as i64;
    if number_row(
        ui,
        "Text cap (KB)",
        &mut kb,
        1,
        64 * 1024,
        "Text copies larger than this are not recorded.",
    ) {
        let bytes = kb as usize * 1024;
        cfg.max_entry_bytes = bytes;
        save(e, |c| c.max_entry_bytes = bytes);
    }
    let mut mb = (cfg.max_image_bytes / (1024 * 1024)).max(1) as i64;
    if number_row(
        ui,
        "Image cap (MB)",
        &mut mb,
        1,
        256,
        "Images whose PNG is larger than this are not recorded.",
    ) {
        let bytes = mb as usize * 1024 * 1024;
        cfg.max_image_bytes = bytes;
        save(e, |c| c.max_image_bytes = bytes);
    }
    if ui
        .checkbox(
            &mut cfg.skip_sensitive_clipboard,
            "Skip password-manager copies",
        )
        .on_hover_text(
            "Don't capture items tagged sensitive by 1Password, Bitwarden, Keychain Access, etc. \
             (org.nspasteboard.ConcealedType / TransientType / AutoGeneratedType). macOS only.",
        )
        .changed()
    {
        let v = cfg.skip_sensitive_clipboard;
        save(e, |c| c.skip_sensitive_clipboard = v);
    }
    if ui
        .checkbox(&mut cfg.capture_paused, "Pause capture")
        .on_hover_text("Stop recording new clipboard items.")
        .changed()
    {
        let v = cfg.capture_paused;
        save(e, |c| c.capture_paused = v);
    }
    if ui
        .checkbox(&mut cfg.persist_history, "Keep history across restarts")
        .on_hover_text(
            "Save clipboard history (encrypted) to disk. Off: only pinned items are \
             written; recent items live in memory only.",
        )
        .changed()
    {
        let v = cfg.persist_history;
        save(e, |c| c.persist_history = v);
    }
}

impl Form {
    /// Hotkeys: show, launcher, copy chord, slot modifier.
    pub fn hotkeys(&mut self, ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
        heading(ui, "Hotkeys");
        if let Some(v) = hotkey_row(
            ui,
            "Show panel",
            &mut self.toggle,
            &cfg.toggle_hotkey,
            "Ctrl+Shift+v · Ctrl+Space · CmdOrCtrl+Shift+v",
        ) {
            cfg.toggle_hotkey = v.clone();
            commit_hotkey(e, |c| c.toggle_hotkey = v);
        }
        if let Some(v) = hotkey_row(
            ui,
            "Show launcher",
            &mut self.menu,
            &cfg.menu_hotkey,
            "Ctrl+Shift+Space · Alt+Space  (lists Clipboard, Processes, …)",
        ) {
            cfg.menu_hotkey = v.clone();
            commit_hotkey(e, |c| c.menu_hotkey = v);
        }
        if let Some(v) = hotkey_row(
            ui,
            "Show processes",
            &mut self.processes,
            &cfg.processes_hotkey,
            "Ctrl+Shift+p  (straight into Processes: search, Enter kills)",
        ) {
            cfg.processes_hotkey = v.clone();
            commit_hotkey(e, |c| c.processes_hotkey = v);
        }
        if let Some(v) = hotkey_row(
            ui,
            "New note",
            &mut self.notes,
            &cfg.notes_hotkey,
            "Ctrl+Shift+n  (the panel as a note editor: label, Enter, type)",
        ) {
            cfg.notes_hotkey = v.clone();
            commit_hotkey(e, |c| c.notes_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Tatami windows",
            &mut self.tatami,
            &cfg.tatami_hotkey,
            "empty = off · Alt+o once Tatami's own overview is unbound",
            true,
        ) {
            cfg.tatami_hotkey = v.clone();
            commit_hotkey(e, |c| c.tatami_hotkey = v);
        }
        note(
            ui,
            "Show Tatami windows is off until you set it. Alt+o is Tatami's overview \
             until you remove \"alt+o\" = \"overview\" from Tatami's keymap; then set it here.",
        );
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show containers",
            &mut self.containers,
            &cfg.containers_hotkey,
            "empty = off · Ctrl+Shift+d  (needs Podman or Docker)",
            true,
        ) {
            cfg.containers_hotkey = v.clone();
            commit_hotkey(e, |c| c.containers_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Kludge",
            &mut self.kludge,
            &cfg.kludge_hotkey,
            "empty = off · Ctrl+Shift+k  (needs the kludge CLI)",
            true,
        ) {
            cfg.kludge_hotkey = v.clone();
            commit_hotkey(e, |c| c.kludge_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show HTTP",
            &mut self.http,
            &cfg.http_hotkey,
            "empty = off · Ctrl+Shift+h  (needs the kludge CLI)",
            true,
        ) {
            cfg.http_hotkey = v.clone();
            commit_hotkey(e, |c| c.http_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Issei",
            &mut self.issei,
            &cfg.issei_hotkey,
            "empty = off · Ctrl+Shift+i  (needs the issei CLI)",
            true,
        ) {
            cfg.issei_hotkey = v.clone();
            commit_hotkey(e, |c| c.issei_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Artifactory",
            &mut self.artifactory,
            &cfg.artifactory_hotkey,
            "empty = off · Ctrl+Shift+a  (the trash can under your alias)",
            true,
        ) {
            cfg.artifactory_hotkey = v.clone();
            commit_hotkey(e, |c| c.artifactory_hotkey = v);
        }
        if let Some(v) = hotkey_row(
            ui,
            "Copy chord",
            &mut self.copy,
            &cfg.copy_hotkey,
            "Ctrl+Shift+c  (sends the OS copy keystroke)",
        ) {
            cfg.copy_hotkey = v.clone();
            commit_hotkey(e, |c| c.copy_hotkey = v);
        }
        if let Some(v) = hotkey_row(
            ui,
            "Slot modifier",
            &mut self.slot,
            &cfg.slot_modifier,
            "Ctrl+Shift · CmdOrCtrl+Shift  (+1…9 pastes a slot)",
        ) {
            cfg.slot_modifier = v.clone();
            commit_hotkey(e, |c| c.slot_modifier = v);
        }
        note(
            ui,
            "A hotkey applies when you leave the field or press Enter; the daemon \
             re-registers its shortcuts without a restart.",
        );
        note(ui, panel_keys_note());
    }
}

/// The Hotkeys section's last line: the keys inside the panel, spelled
/// out (no ⌘ ⌃ ⇧ ⏎ glyphs: the user reads them as keys of their own).
pub fn panel_keys_note() -> String {
    format!(
        "In the panel: {MOD_LABEL}p pin · {MOD_LABEL}s save as secret · {MOD_LABEL}n name · \
         {MOD_LABEL}1–9 assign slot · {MOD_LABEL}Backspace delete · {MOD_LABEL}, settings · Tab switch tabs · \
         in the launcher: Enter or Right open, Left or Esc back"
    )
}

impl Form {
    /// Kludge: the profile its Cloud menu uses; HTTP's (3.18.0) its own.
    pub fn kludge(&mut self, ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
        heading(ui, "Kludge");
        if let Some(v) = hotkey_row_inner(
            ui,
            "Profile",
            &mut self.kludge_profile,
            &cfg.kludge_profile,
            "empty = Kludge's active profile · dev · sandbox",
            true,
        ) {
            cfg.kludge_profile = v.clone();
            save(e, |c| c.kludge_profile = v);
        }
        note(
            ui,
            "Passed as --profile to Kludge's Cloud verbs. The panel's Kludge › Profile \
             row picks one too.",
        );
        heading(ui, "HTTP");
        if let Some(v) = hotkey_row_inner(
            ui,
            "Profile",
            &mut self.http_profile,
            &cfg.http_profile,
            "empty = Kludge's active profile · dev · sandbox",
            true,
        ) {
            cfg.http_profile = v.clone();
            save(e, |c| c.http_profile = v);
        }
        note(
            ui,
            "Passed as --profile to Kludge's HTTP verbs (as --env to a collection run). \
             The panel's HTTP › Profile row picks one too.",
        );
    }
}

impl Form {
    /// Artifactory (3.15.0; three fields since 3.17.4): the base URL, the
    /// repositories files were deleted from, and the package prefixes its
    /// trash can is listed under. Each is saved when the field is left or
    /// Enter is pressed, so a half-typed URL is never called.
    pub fn artifactory(&mut self, ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
        heading(ui, "Artifactory");
        if let Some(v) = hotkey_row_inner(
            ui,
            "Base URL",
            &mut self.artifactory_url,
            &cfg.artifactory_url,
            "artifactory.example.com  (https:// is assumed)",
            true,
        ) {
            // As typed, with https:// when it names no scheme.
            let v = crate::sources::artifactory::api::normalize_base(&v);
            cfg.artifactory_url = v.clone();
            save(e, |c| c.artifactory_url = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Repository",
            &mut self.artifactory_repo,
            &cfg.artifactory_repo,
            "pypi-prereleases-local  (the repository files were deleted from)",
            true,
        ) {
            cfg.artifactory_repo = v.clone();
            save(e, |c| c.artifactory_repo = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Package prefixes",
            &mut self.artifactory_alias,
            &cfg.artifactory_alias,
            "xxx-xxxx-  (a package-name prefix)",
            true,
        ) {
            cfg.artifactory_alias = v.clone();
            save(e, |c| c.artifactory_alias = v);
        }
        note(
            ui,
            "Base URL: e.g. artifactory.example.com. A URL that does not end in /artifactory is \
             tried as typed, then with /artifactory (where a JFrog Platform host keeps the API); \
             the panel's Test connection names each URL it tried. Repository: e.g. \
             pypi-prereleases-local; only its part of the trash can is read (recommended; a \
             login that is not an admin may need it). Package prefixes: e.g. xxx-xxxx-; -, _ and \
             . count as the same. Repository and Package prefixes take a comma-separated list \
             for more than one.",
        );
        note(
            ui,
            "The launcher's Artifactory entry lists the packages under the prefixes in the trash \
             can and restores a version (its .tar.gz and .whl) with Ctrl+Enter, twice. The user \
             ID and password are set in the panel (Artifactory › Update credentials) and kept \
             encrypted in ~/.pluck/artifactory.json.",
        );
    }
}

/// Containers: show stopped ones too, and the terminal a shell opens in.
pub fn containers(ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
    heading(ui, "Containers");
    if ui
        .checkbox(&mut cfg.containers_show_all, "Show stopped containers too")
        .on_hover_text(format!(
            "Off: the Containers source lists running containers only. {MOD_LABEL}a in the \
             panel flips this too."
        ))
        .changed()
    {
        let v = cfg.containers_show_all;
        save(e, |c| c.containers_show_all = v);
    }
    let found = crate::terminal::Installed::detect();
    let label = |v: &str| -> String {
        match crate::terminal::Kind::from_config(v) {
            Some(k) if found.has(k) => k.label().to_string(),
            Some(k) => format!("{} (not installed)", k.label()),
            None => match crate::terminal::choose("auto", &found) {
                Ok(k) => format!("Automatic ({})", k.label()),
                Err(_) => "Automatic".to_string(),
            },
        }
    };
    let mut pick = cfg.terminal.clone();
    ui.horizontal(|ui| {
        ui.add_sized([LABEL_W, 18.0], egui::Label::new("Terminal"));
        egui::ComboBox::from_id_salt("terminal")
            .selected_text(label(&pick))
            .show_ui(ui, |ui| {
                for v in crate::terminal::CONFIG_VALUES {
                    ui.selectable_value(&mut pick, v.to_string(), label(v));
                }
            });
    });
    if pick != cfg.terminal {
        cfg.terminal = pick.clone();
        save(e, |c| c.terminal = pick);
    }
    note(
        ui,
        "Where Enter (a shell), Ctrl+l (logs) and the Podman machine's ssh open. Automatic: \
         the first installed of Plyterm, Ghostty, kitty, Terminal.",
    );
}

/// Appearance: theme, custom colours, panel width and rows.
pub fn appearance(ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
    heading(ui, "Appearance");
    let mut follow = cfg.theme == Theme::Auto;
    if ui
        .checkbox(&mut follow, "Follow system theme")
        .on_hover_text("Adapts to the OS light/dark mode. Turn off to use custom colours.")
        .changed()
    {
        cfg.theme = if follow { Theme::Auto } else { Theme::Custom };
        let t = cfg.theme;
        save(e, |c| c.theme = t);
    }
    ui.add_enabled_ui(cfg.theme == Theme::Custom, |ui| {
        if text_row(
            ui,
            "Background",
            &mut cfg.background_color,
            "rgba(28,28,30,0.85) · #1e1e1e",
        ) {
            let v = cfg.background_color.clone();
            save(e, |c| c.background_color = v);
        }
        if text_row(ui, "Text colour", &mut cfg.text_color, "#f0f0f0 · white") {
            let v = cfg.text_color.clone();
            save(e, |c| c.text_color = v);
        }
    });
    let mut w = cfg.panel_width as i64;
    if number_row(
        ui,
        "Panel width (pt)",
        &mut w,
        360,
        1200,
        "Panel width; it is centred on the monitor under the cursor.",
    ) {
        cfg.panel_width = w as u32;
        save(e, |c| c.panel_width = w as u32);
    }
    let mut rows = cfg.panel_rows as i64;
    if number_row(
        ui,
        "Panel rows",
        &mut rows,
        3,
        20,
        "Most rows the panel shows before it scrolls; it shrinks when fewer items match.",
    ) {
        cfg.panel_rows = rows as usize;
        save(e, |c| c.panel_rows = rows as usize);
    }
}

fn save(e: &mut Edits, f: impl FnOnce(&mut Config)) {
    config::update(f);
    e.saved = true;
}

fn commit_hotkey(e: &mut Edits, f: impl FnOnce(&mut Config)) {
    save(e, f);
    e.hotkeys = true;
}

fn label(ui: &mut Ui, text: &str) {
    ui.add_sized([LABEL_W, 18.0], egui::Label::new(text));
}

/// Label + single-line text field. Returns true when the text changed.
fn text_row(ui: &mut Ui, name: &str, value: &mut String, hint: &str) -> bool {
    ui.horizontal(|ui| {
        label(ui, name);
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .changed()
    })
    .inner
}

/// An accelerator field over a draft. Returns the new value when an edit
/// is committed (the field lost focus, which Enter also does) and differs
/// from `current`.
fn hotkey_row(
    ui: &mut Ui,
    name: &str,
    draft: &mut Option<String>,
    current: &str,
    hint: &str,
) -> Option<String> {
    hotkey_row_inner(ui, name, draft, current, hint, false)
}

/// `hotkey_row`; with `allow_blank`, clearing the field is a change too
/// (an optional hotkey, off when blank).
fn hotkey_row_inner(
    ui: &mut Ui,
    name: &str,
    draft: &mut Option<String>,
    current: &str,
    hint: &str,
    allow_blank: bool,
) -> Option<String> {
    ui.horizontal(|ui| {
        label(ui, name);
        let mut text = draft.clone().unwrap_or_else(|| current.to_string());
        let r = ui.add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if r.changed() {
            *draft = Some(text.clone());
        }
        if !r.lost_focus() {
            return None;
        }
        let v = draft.take()?.trim().to_string();
        ((allow_blank || !v.is_empty()) && v != current).then_some(v)
    })
    .inner
}

/// Label + drag-value. Returns true when the value changed (already clamped).
fn number_row(ui: &mut Ui, name: &str, value: &mut i64, min: i64, max: i64, hint: &str) -> bool {
    ui.horizontal(|ui| {
        label(ui, name);
        ui.add(egui::DragValue::new(value).range(min..=max).speed(1.0))
            .on_hover_text(hint)
            .changed()
    })
    .inner
}
