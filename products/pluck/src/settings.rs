//! The Settings sections (decision 12): General, Capture, Hotkeys, Browser
//! (3.22.0), Appearance and Help (the panel's keys, `keys::help`, then
//! where the main menu's entries went, 3.22.0), drawn by the Settings window (`settings_app.rs`). The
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
    /// 3.51.0: Keys' hotkey (every product's keys).
    keys: Option<String>,
    artifactory_url: Option<String>,
    artifactory_repo: Option<String>,
    artifactory_alias: Option<String>,
    copy: Option<String>,
    slot: Option<String>,
    browser: Option<String>,
    /// 3.35.0: Passwords' hotkey, and the jump keys while typed (and why
    /// the last ones were refused).
    passwords: Option<String>,
    jump_keys: Option<String>,
    jump_said: Option<String>,
    /// Settings › Browser's Confluence address while typed, and what the
    /// last one saved said (which search path, or why it was refused).
    confluence: Option<String>,
    confluence_said: Option<(bool, String)>,
    /// Settings › Browser's Jira address while typed (3.26.0), and what
    /// the last one saved said.
    jira: Option<String>,
    jira_said: Option<(bool, String)>,
    /// Settings › Browser's GitHub host, clone roots and orgs while typed
    /// (3.28.0), and what the last host saved said.
    github_host: Option<String>,
    github_said: Option<(bool, String)>,
    repo_roots: Option<String>,
    pr_orgs: Option<String>,
    /// An engine's template while typed, by its place in the list.
    engine_drafts: std::collections::HashMap<usize, Option<String>>,
    /// A new engine: its name and template, and why it was refused.
    new_engine: (String, String),
    engine_said: Option<String>,
    /// Settings › Help's filter over the panel's keys.
    help_filter: String,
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

/// Settings › Hotkeys' tuck row (3.50.0): its name, and what it does
/// (fixed, not set here).
pub const TUCK_ROW: (&str, &str) = (
    "Tuck away",
    "Ctrl+Shift+h in any view of the panel tucks it away, everything kept; again, from any \
     app, brings it back as it was. Fixed: it is not set here.",
);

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
        // 3.50.0: the tuck key, with the others (read-only: fixed).
        ui.horizontal(|ui| {
            label(ui, TUCK_ROW.0);
            ui.label(RichText::new(crate::app::TUCK_KEY).monospace());
        });
        note(ui, TUCK_ROW.1);
        if let Some(v) = hotkey_row(
            ui,
            "Show launcher",
            &mut self.menu,
            &cfg.menu_hotkey,
            "Ctrl+Shift+Space · Alt+Space  (the main menu; Space or this key again: jump keys)",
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
            "Show Windows",
            &mut self.tatami,
            &cfg.tatami_hotkey,
            "empty = off · Alt+o once Tatami's own overview is unbound  (System › Windows)",
            true,
        ) {
            cfg.tatami_hotkey = v.clone();
            commit_hotkey(e, |c| c.tatami_hotkey = v);
        }
        note(
            ui,
            "Show Windows (Tatami's windows) is off until you set it. Alt+o is Tatami's overview \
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
            "Show Code",
            &mut self.kludge,
            &cfg.kludge_hotkey,
            "empty = off · Ctrl+Shift+k  (the Code group; needs the kludge CLI)",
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
            "empty = off · Ctrl+Shift+u  (needs the kludge CLI)",
            true,
        ) {
            cfg.http_hotkey = v.clone();
            commit_hotkey(e, |c| c.http_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Projects",
            &mut self.issei,
            &cfg.issei_hotkey,
            "empty = off · Ctrl+Shift+i  (Run › Projects; needs the issei CLI)",
            true,
        ) {
            cfg.issei_hotkey = v.clone();
            commit_hotkey(e, |c| c.issei_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Artifacts",
            &mut self.artifactory,
            &cfg.artifactory_hotkey,
            "empty = off  (Artifactory's trash can under your alias)",
            true,
        ) {
            cfg.artifactory_hotkey = v.clone();
            commit_hotkey(e, |c| c.artifactory_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Keys",
            &mut self.keys,
            &cfg.keys_hotkey,
            "empty = off  (System › Keys: every installed product's keys)",
            true,
        ) {
            cfg.keys_hotkey = v.clone();
            commit_hotkey(e, |c| c.keys_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Browser",
            &mut self.browser,
            &cfg.browser_hotkey,
            "empty = off · Ctrl+Shift+a  (type, Enter: a Google search)",
            true,
        ) {
            cfg.browser_hotkey = v.clone();
            commit_hotkey(e, |c| c.browser_hotkey = v);
        }
        if let Some(v) = hotkey_row_inner(
            ui,
            "Show Passwords",
            &mut self.passwords,
            &cfg.passwords_hotkey,
            "empty = off · Ctrl+Shift+y  (Yoink's logins; needs the yoink CLI)",
            true,
        ) {
            cfg.passwords_hotkey = v.clone();
            commit_hotkey(e, |c| c.passwords_hotkey = v);
        }
        note(
            ui,
            "Ctrl+Shift+b, k and h are Ply's (it gives every Cmd chord a Ctrl+Shift twin) and \
             Ctrl+Shift+h is the panel's tuck key, so Browser and Passwords default to \
             Ctrl+Shift+a and Ctrl+Shift+y, and HTTP has none until you set one.",
        );
        self.jump_keys_row(ui, cfg, e);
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

impl Form {
    /// The jump keys (3.35.0): `Space` on the main menu's empty search
    /// shows them; each letter opens its entry. Changed ones are typed as
    /// `name=letter`, comma-separated.
    fn jump_keys_row(&mut self, ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
        let current = jump_keys_text(&cfg.jump_keys);
        ui.horizontal(|ui| {
            label(ui, "Jump keys");
            let mut text = self.jump_keys.clone().unwrap_or_else(|| current.clone());
            let r = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("changed letters: dynamodb=y, s3=3")
                    .desired_width(f32::INFINITY),
            );
            if r.changed() {
                self.jump_keys = Some(text);
            }
            if r.lost_focus()
                && let Some(t) = self.jump_keys.take()
            {
                match parse_jump_keys(&t) {
                    Ok(map) => {
                        self.jump_said = None;
                        if map != cfg.jump_keys {
                            cfg.jump_keys = map.clone();
                            save(e, |c| c.jump_keys = map);
                        }
                    }
                    Err(why) => self.jump_said = Some(why),
                }
            }
        });
        if let Some(why) = &self.jump_said {
            note(ui, why.clone());
        }
        let letters = crate::sources::root::jump_letters(&cfg.jump_keys);
        let table: Vec<String> = crate::sources::root::JUMPS
            .iter()
            .zip(letters)
            .map(|(j, l)| match l {
                Some(l) => format!("{l} {}", j.label),
                None => format!("(none) {}", j.label),
            })
            .collect();
        note(
            ui,
            format!(
                "Space on the main menu with nothing typed (or the launcher's key again) shows \
                 these; one letter opens it, Esc leaves. Names: {}. Now: {}.",
                crate::sources::root::JUMPS
                    .iter()
                    .map(|j| j.name)
                    .collect::<Vec<_>>()
                    .join(", "),
                table.join(" · ")
            ),
        );
    }
}

/// `jump_keys` as the field shows it: `name=letter, …`.
pub fn jump_keys_text(map: &std::collections::BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The field's `name=letter, …`: every name a jump's, every letter one
/// letter or digit.
pub fn parse_jump_keys(text: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut map = std::collections::BTreeMap::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, letter) = part
            .split_once('=')
            .ok_or_else(|| format!("{part}: write name=letter"))?;
        let name = name.trim().to_lowercase();
        if !crate::sources::root::JUMPS.iter().any(|j| j.name == name) {
            return Err(format!("{name}: not a jump (see the names below)"));
        }
        let l = crate::sources::root::jump_letter(letter)
            .ok_or_else(|| format!("{name}: one letter or digit"))?;
        map.insert(name, l.to_string());
    }
    Ok(map)
}

/// The Hotkeys section's last line: the keys inside the panel, spelled
/// out (no ⌘ ⌃ ⇧ ⏎ glyphs: the user reads them as keys of their own).
pub fn panel_keys_note() -> String {
    format!(
        "In the panel: {MOD_LABEL}p pin · {MOD_LABEL}s save as secret · {MOD_LABEL}n name · \
         {MOD_LABEL}1–9 assign slot · {MOD_LABEL}Backspace delete · {MOD_LABEL}, settings · Tab switch tabs · \
         in the launcher: Enter or Right open, Left or Esc back, Space (nothing typed) jump keys · \
         in a reading view: {} expanded or compact (code search opens expanded, the rest compact) · \
         anywhere: {} tucks it away ({} again from any app, or the toggle hotkey, brings it back as it was)",
        crate::app::EXPAND_KEY,
        crate::app::TUCK_KEY,
        crate::app::TUCK_KEY
    )
}

impl Form {
    /// Browser (3.22.0): its search engines, the Confluence helper. An
    /// engine is `https://` with `{}` where the words go; Pluck builds the
    /// URL (the words percent-encoded) and Ermine opens it.
    pub fn browser(&mut self, ui: &mut Ui, cfg: &mut Config, e: &mut Edits) {
        use crate::sources::browser::{check_template, confluence_template, with_confluence};
        heading(ui, "Browser");
        // 3.41.0: Enter on a Google search shows text, or opens the page.
        let mut text = cfg.browser_search != crate::config::BROWSER_SEARCH_PAGE;
        if ui
            .checkbox(&mut text, "Searches show text results")
            .on_hover_text(
                "On: Enter on Search Google shows the top 10 results and Google's AI Overview \
                 in the panel (Ermine reads the page out of sight); Shift+Enter and Ctrl+Enter \
                 still open the page. Off: Enter opens the results page in Ermine.",
            )
            .changed()
        {
            let v = if text {
                crate::config::BROWSER_SEARCH_TEXT
            } else {
                crate::config::BROWSER_SEARCH_PAGE
            };
            cfg.browser_search = v.to_string();
            save(e, |c| c.browser_search = v.to_string());
        }
        // Confluence: the address it is opened at; the search path follows.
        let base = cfg
            .browser_engines
            .iter()
            .find(|g| g.name == "Confluence")
            .and_then(|g| {
                g.url
                    .split_once("/wiki/search")
                    .or(g.url.split_once("/dosearchsite"))
            })
            .map(|(b, _)| b.to_string())
            .unwrap_or_default();
        if let Some(v) = hotkey_row_inner(
            ui,
            "Confluence address",
            &mut self.confluence,
            &base,
            "https://wiki.work.example  or  https://work.atlassian.net",
            false,
        ) {
            self.confluence_said = Some(match confluence_template(&v) {
                Ok((t, form)) => {
                    let all = with_confluence(&cfg.browser_engines, &t);
                    cfg.browser_engines = all.clone();
                    save(e, |c| c.browser_engines = all);
                    (true, format!("{}: {t}", form.words()))
                }
                Err(why) => (false, why),
            });
        }
        if let Some((ok, said)) = &self.confluence_said {
            let c = if *ok {
                ui.visuals().weak_text_color()
            } else {
                egui::Color32::from_rgb(220, 90, 80)
            };
            ui.label(RichText::new(said).size(10.5).color(c));
        }
        // Jira (3.26.0): where a typed key or `@person` opens; empty is
        // Issei's `jira-url`.
        if let Some(v) = hotkey_row_inner(
            ui,
            "Jira address",
            &mut self.jira,
            &cfg.browser_jira,
            "empty = Issei's jira-url · https://jira.work.example",
            true,
        ) {
            self.jira_said = Some(match crate::sources::browser::jira_address(&v) {
                Ok(a) => {
                    cfg.browser_jira = a.clone();
                    let said = if a.is_empty() {
                        "empty: Issei's jira-url is used (issei settings get jira-url)".to_string()
                    } else {
                        format!("PROJ-2134 opens {a}/browse/PROJ-2134")
                    };
                    save(e, |c| c.browser_jira = a);
                    (true, said)
                }
                Err(why) => (false, why),
            });
        }
        if let Some((ok, said)) = &self.jira_said {
            let c = if *ok {
                ui.visuals().weak_text_color()
            } else {
                egui::Color32::from_rgb(220, 90, 80)
            };
            ui.label(RichText::new(said).size(10.5).color(c));
        }
        // Pull requests (3.28.0): the GitHub host, where clones are, the
        // orgs. Empty host and roots: Ermine's extras.toml, else
        // github.com and ~/source.
        if let Some(v) = hotkey_row_inner(
            ui,
            "GitHub host",
            &mut self.github_host,
            &cfg.browser_github_host,
            "empty = Ermine's extras.toml, else github.com",
            true,
        ) {
            self.github_said = Some(match crate::sources::github::clean_host(&v) {
                Ok(h) => {
                    cfg.browser_github_host = h.clone();
                    let said = if h.is_empty() {
                        "empty: Ermine's extras.toml [github] host, else github.com".to_string()
                    } else {
                        format!(
                            "gh runs with GH_HOST={h}; log in with gh auth login --hostname {h}"
                        )
                    };
                    save(e, |c| c.browser_github_host = h);
                    (true, said)
                }
                Err(why) => (false, why),
            });
        }
        if let Some((ok, said)) = &self.github_said {
            let c = if *ok {
                ui.visuals().weak_text_color()
            } else {
                egui::Color32::from_rgb(220, 90, 80)
            };
            ui.label(RichText::new(said).size(10.5).color(c));
        }
        let roots = cfg.browser_repo_roots.join(", ");
        if let Some(v) = hotkey_row_inner(
            ui,
            "Clone roots",
            &mut self.repo_roots,
            &roots,
            "empty = extras.toml's roots, else ~/source · comma-separated",
            true,
        ) {
            let all = crate::sources::github::split_roots(&v);
            cfg.browser_repo_roots = all.clone();
            save(e, |c| c.browser_repo_roots = all);
        }
        let orgs = cfg.browser_pr_orgs.join(", ");
        if let Some(v) = hotkey_row_inner(
            ui,
            "Pull request orgs",
            &mut self.pr_orgs,
            &orgs,
            "acme, octo · Pull requests › Orgs lists their open ones",
            true,
        ) {
            let all = crate::sources::github::split_list(&v);
            cfg.browser_pr_orgs = all.clone();
            save(e, |c| c.browser_pr_orgs = all);
        }
        // The engines: each a `Search <name>…` row; the template edited
        // in place (saved when the field is left), or removed.
        let mut remove = None;
        for (i, g) in cfg.browser_engines.clone().iter().enumerate() {
            let draft = self.engine_drafts.entry(i).or_default();
            let edited = hotkey_row_inner(ui, &g.name, draft, &g.url, "https://…{}…", false);
            if let Some(v) = edited {
                match check_template(&v) {
                    Ok(()) => {
                        cfg.browser_engines[i].url = v.clone();
                        save(e, |c| {
                            if let Some(x) = c.browser_engines.get_mut(i) {
                                x.url = v;
                            }
                        });
                        self.engine_said = None;
                    }
                    Err(why) => self.engine_said = Some(format!("{}: {why}", g.name)),
                }
            }
            if ui.small_button(format!("Remove {}", g.name)).clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            cfg.browser_engines.remove(i);
            let all = cfg.browser_engines.clone();
            save(e, |c| c.browser_engines = all);
            self.engine_drafts.clear();
        }
        ui.horizontal(|ui| {
            label(ui, "Add an engine");
            ui.add(
                egui::TextEdit::singleline(&mut self.new_engine.0)
                    .hint_text("Jira")
                    .desired_width(90.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.new_engine.1)
                    .hint_text("https://jira.work.example/issues/?jql=text~\"{}\"")
                    .desired_width(f32::INFINITY),
            );
        });
        if ui.small_button("Add").clicked() {
            let (name, url) = (self.new_engine.0.trim(), self.new_engine.1.trim());
            match (name.is_empty(), check_template(url)) {
                (true, _) => self.engine_said = Some("name the engine first".into()),
                (false, Err(why)) => self.engine_said = Some(why),
                (false, Ok(())) => {
                    cfg.browser_engines.push(config::Engine {
                        name: name.to_string(),
                        url: url.to_string(),
                    });
                    let all = cfg.browser_engines.clone();
                    save(e, |c| c.browser_engines = all);
                    self.new_engine = Default::default();
                    self.engine_said = None;
                }
            }
        }
        if let Some(said) = &self.engine_said {
            ui.label(
                RichText::new(said)
                    .size(10.5)
                    .color(egui::Color32::from_rgb(220, 90, 80)),
            );
        }
        note(
            ui,
            "Each engine is a Search <name>: <what you typed> row when you type in Browser, and \
             at the main menu once 2 or more characters are typed. Enter opens the results in a \
             new tab of Ermine, Shift+Enter in a pane beside the page, Ctrl+Enter private. \
             Confluence: type the \
             address you open it at; a host ending in atlassian.net takes Cloud's path \
             (/wiki/search), any other Server's (/dosearchsite.action). Pluck never calls \
             Confluence: Ermine opens the page, with Ermine's sign-in. Jira: a key typed in \
             Browser (proj-2134) is Open PROJ-2134 in Jira, first; @userid (or @me) is Jira: \
             assigned to userid. Left empty, Issei's jira-url is used. Pull requests: gh search \
             prs on the GitHub host (Mine, Waiting on my review, My repos: the clones under the \
             roots, four levels deep; Orgs: the orgs above), cached 5 minutes, Ctrl+r refreshes. \
             Code › Repos browses a repository on the same host without a clone (Ctrl+g on a \
             pull request opens its branch there). Pluck never runs gh auth: log in with gh auth login --hostname <host> in a terminal.",
        );
    }
}

impl Form {
    /// Help: the panel's keys (`keys::help`, as its Help view, `Ctrl+/`,
    /// shows them), filtered by what is typed above them; then (3.22.0)
    /// where the main menu's entries went.
    pub fn help(&mut self, ui: &mut Ui, cfg: &Config) {
        heading(ui, "Help");
        note(
            ui,
            format!(
                "The panel's keys; {} in the panel shows them too. Type to filter.",
                crate::keys::HELP.keys[0]
            ),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.help_filter)
                .hint_text("filter: copy, note editor, Ctrl+e…")
                .desired_width(f32::INFINITY),
        );
        let shown = crate::keys::help(cfg).filter(&self.help_filter);
        if shown.is_empty() {
            note(ui, "No keys match.");
        }
        let weak = ui.visuals().weak_text_color();
        egui::Grid::new("pluck-help-keys")
            .num_columns(2)
            .spacing([16.0, 2.0])
            .show(ui, |ui| {
                for l in shown.lines() {
                    match l {
                        klug_help::Line::Heading(t) => {
                            ui.label(RichText::new(t).size(11.5).strong());
                            ui.end_row();
                        }
                        klug_help::Line::Group(g) => {
                            ui.label(RichText::new(format!("  {g}")).size(11.0).color(weak));
                            ui.end_row();
                        }
                        klug_help::Line::Key { keys, what, nested } => {
                            let pad = if nested { "      " } else { "  " };
                            ui.label(RichText::new(format!("{pad}{keys}")).size(11.0).monospace());
                            ui.label(RichText::new(what).size(11.0));
                            ui.end_row();
                        }
                    }
                }
            });
        where_things_went(ui);
    }
}

/// Help (3.22.0): where the main menu's entries went.
fn where_things_went(ui: &mut Ui) {
    note(
        ui,
        "Where things went (3.22.0): type a product's name at the main menu to find it.",
    );
    egui::Grid::new("pluck-where-things-went")
        .num_columns(2)
        .spacing([16.0, 2.0])
        .show(ui, |ui| {
            for (old, new) in WHERE_THINGS_WENT.iter().copied() {
                ui.label(
                    RichText::new(old)
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.label(RichText::new(new).size(11.0));
                ui.end_row();
            }
        });
}

/// Old place → new place (3.22.0).
pub const WHERE_THINGS_WENT: [(&str, &str); 16] = [
    ("Processes", "System › Processes"),
    ("Tatami", "System › Windows"),
    ("Containers", "Run › Containers"),
    ("Kludge › Code index (kg)", "Code › Search code"),
    ("Kludge › Ask Kludge…", "Code › Ask"),
    ("Kludge › Notes", "Code › Knowledge notes"),
    ("Kludge › Open Kludge", "Code › Open editor"),
    ("Kludge › Cloud", "Data & cloud › Cloud"),
    (
        "Kludge › Profile",
        "Data & cloud › Cloud › Account › Profile",
    ),
    ("Kludge › DB", "Data & cloud › Databases"),
    ("Kludge › Check Kludge", "System › Check tools"),
    ("HTTP", "Data & cloud › HTTP"),
    ("Issei", "Run › Projects"),
    ("Artifactory", "Run › Artifacts"),
    (
        "Ctrl+, (Settings)",
        "System › Settings (Ctrl+, still works)",
    ),
    (
        "(new)",
        "Browser: tabs, panes, Google and Confluence search",
    ),
];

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

#[cfg(test)]
mod jump_key_tests {
    use super::*;

    #[test]
    fn the_jump_keys_field_reads_name_equals_letter() {
        let m = parse_jump_keys(" DynamoDB=Y, s3 = 3 ,").unwrap();
        assert_eq!(jump_keys_text(&m), "dynamodb=y, s3=3");
        assert_eq!(parse_jump_keys("").unwrap().len(), 0);
        assert!(
            parse_jump_keys("nope=x")
                .unwrap_err()
                .contains("not a jump")
        );
        assert!(parse_jump_keys("s3=xy").unwrap_err().contains("one letter"));
        assert!(parse_jump_keys("s3").is_err());
    }
}
