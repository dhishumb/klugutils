//! The run box: a project folder and the command to start there.
//!
//! The folder follows what the app suggests (the project selected or
//! open, else the last one used) until it is typed or picked from ⏷
//! (recent folders and your running projects). When the folder changes,
//! the command it last ran is filled in, unless something else was typed,
//! so opening a project again and pressing Enter runs it again, with the
//! `NAME=value` words it had in front (`AWS_ENDPOINT_URL=…`). A key is a
//! secret only by its name: a secret-named one's value is never kept, so
//! its name shows as a hint (`OPENAI_API_KEY=…`) and it is typed again.

use egui::{RichText, TextEdit, Ui};

use crate::picker::PickerAction;
use crate::theme::Tone;

/// A folder ⏷ offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChoice {
    /// As it goes in the box (`~/src/app`).
    pub folder: String,
    /// What to call it (the project's name), when known.
    pub name: Option<String>,
}

/// A command run in a folder before, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunBefore {
    /// The command after its leading `NAME=value` words.
    pub command: String,
    /// Those words' names.
    pub names: Vec<String>,
}

/// What the app knows for the run box this frame.
#[derive(Clone, Debug, Default)]
pub struct RunMemory {
    /// The folder shown until one is typed or picked.
    pub default_folder: String,
    /// Folders used before, newest first.
    pub recent: Vec<FolderChoice>,
    /// Your projects running now.
    pub projects: Vec<FolderChoice>,
    /// Commands run in the folder shown, newest first.
    pub commands: Vec<RunBefore>,
}

/// The run box's state. See the module docs.
#[derive(Debug, Default)]
pub struct RunBox {
    folder: String,
    /// The folder was typed or picked: it no longer follows the default.
    chosen: bool,
    command: String,
    /// The command the box filled in (unchanged since: it may be
    /// replaced when the folder changes).
    filled: Option<String>,
    /// The folder the command was last filled for.
    filled_for: Option<String>,
    /// Give the command box the keyboard next frame.
    focus: bool,
}

impl RunBox {
    /// The folder shown: the chosen one, else `default`.
    pub fn folder_or<'a>(&'a self, default: &'a str) -> &'a str {
        if self.chosen { &self.folder } else { default }
    }

    /// Show `folder`, as if picked.
    pub fn set_folder(&mut self, folder: &str) {
        self.folder = folder.to_string();
        self.chosen = true;
    }

    /// Follow the app's default folder again.
    pub fn follow_default(&mut self) {
        self.chosen = false;
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn set_command(&mut self, c: &str) {
        self.command = c.to_string();
    }

    /// Give the command box the keyboard on the next frame.
    pub fn focus(&mut self) {
        self.focus = true;
    }

    /// Fill in the folder's last command when the folder changed and
    /// nothing else was typed.
    fn follow(&mut self, mem: &RunMemory) {
        if !self.chosen {
            self.folder = mem.default_folder.clone();
        }
        if self.filled_for.as_deref() == Some(self.folder.as_str()) {
            return;
        }
        let untouched =
            self.command.trim().is_empty() || self.filled.as_deref() == Some(self.command.as_str());
        if untouched {
            self.command = mem
                .commands
                .first()
                .map(|c| c.command.clone())
                .unwrap_or_default();
            self.filled = Some(self.command.clone());
        }
        self.filled_for = Some(self.folder.clone());
    }

    /// Draw it: the folder, the command and Run, the hint, "Decrypt
    /// HTTPS". `mem.commands` are the shown folder's (see
    /// [`RunBox::folder_or`]).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        mem: &RunMemory,
        decrypt: &mut bool,
    ) -> Option<PickerAction> {
        self.follow(mem);
        let mut action = None;
        let mut run = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("in").weak())
                .on_hover_text("the folder the command starts in");
            let r = ui.add(
                TextEdit::singleline(&mut self.folder)
                    .hint_text("project folder, ~/…")
                    .desired_width((ui.available_width() - 30.0).max(60.0)),
            );
            let r = r.on_hover_text(if self.folder.is_empty() {
                "the folder the command starts in: a path, ~/… works"
            } else {
                self.folder.as_str()
            });
            if r.changed() {
                self.chosen = true;
            }
            run |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let picked = folder_menu(ui, mem);
            if let Some(f) = picked {
                self.set_folder(&f);
            }
        });
        ui.horizontal(|ui| {
            let more = mem.commands.len() > 1;
            let r = ui.add(
                TextEdit::singleline(&mut self.command)
                    .id(egui::Id::new("earwig-run-command"))
                    .hint_text("e.g. uv run server.py")
                    .desired_width(
                        (ui.available_width() - if more { 72.0 } else { 44.0 }).max(60.0),
                    ),
            );
            if std::mem::take(&mut self.focus) {
                r.request_focus();
                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                    let end = egui::text::CCursor::new(self.command.chars().count());
                    st.cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    st.store(ui.ctx(), r.id);
                }
            }
            run |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if more {
                let r = ui.menu_button("\u{23F7}", |ui| {
                    for c in &mem.commands {
                        if ui.button(RichText::new(&c.command).monospace()).clicked() {
                            self.command = c.command.clone();
                            self.filled = Some(c.command.clone());
                            ui.close();
                        }
                    }
                });
                r.response
                    .on_hover_text("commands run in this folder before, newest first");
            }
            if ui
                .button("Run")
                .on_hover_text(
                    "start it in the folder above, with earwig's helpers loaded (as Restart \
                     under earwig): output, requests on the app's ports, Python and Node \
                     profiling",
                )
                .clicked()
            {
                run = true;
            }
        });
        let typed = self.command.trim();
        if let Some(before) = mem
            .commands
            .iter()
            .find(|c| c.command == typed && !c.names.is_empty())
        {
            let names: Vec<String> = before.names.iter().map(|n| format!("{n}=…")).collect();
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "last time also {}: secret-named, so not kept; type it in front again",
                        names.join(" ")
                    ))
                    .small()
                    .color(Tone::Warn.of(ui)),
                )
                .wrap(),
            );
        }
        if run && !typed.is_empty() {
            action = Some(PickerAction::Launch {
                folder: self.folder.trim().to_string(),
                command: typed.to_string(),
            });
            self.filled = Some(self.command.clone());
        }
        ui.checkbox(decrypt, "Decrypt HTTPS (launch through proxy)")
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

/// ⏷ beside the folder: recent folders and your running projects. The
/// folder picked, if one was.
fn folder_menu(ui: &mut Ui, mem: &RunMemory) -> Option<String> {
    let mut picked = None;
    let r = ui.menu_button("\u{23F7}", |ui| {
        let mut any = false;
        for (title, list) in [("Recent", &mem.recent), ("Your projects", &mem.projects)] {
            if list.is_empty() {
                continue;
            }
            ui.label(RichText::new(title).weak().small());
            for c in list {
                let text = match &c.name {
                    Some(n) => format!("{n}  {}", c.folder),
                    None => c.folder.clone(),
                };
                if ui.button(text).clicked() {
                    picked = Some(c.folder.clone());
                    ui.close();
                }
            }
            any = true;
        }
        if !any {
            ui.label(
                RichText::new("no folder used yet: type one (~ works)")
                    .weak()
                    .small(),
            );
        }
    });
    r.response
        .on_hover_text("recent folders and your projects running now");
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(default: &str, cmds: &[&str]) -> RunMemory {
        RunMemory {
            default_folder: default.into(),
            commands: cmds
                .iter()
                .map(|c| RunBefore {
                    command: c.to_string(),
                    names: Vec::new(),
                })
                .collect(),
            ..RunMemory::default()
        }
    }

    #[test]
    fn the_folders_last_command_fills_in_unless_something_was_typed() {
        let mut b = RunBox::default();
        b.follow(&mem("~/a", &["uv run a.py", "older"]));
        assert_eq!(b.folder_or("~/a"), "~/a");
        assert_eq!(b.command(), "uv run a.py");
        // Another project: its command replaces the filled one.
        b.follow(&mem("~/b", &["npm start"]));
        assert_eq!(b.command(), "npm start");
        // Typed: kept across folders.
        b.set_command("cargo run");
        b.follow(&mem("~/a", &["uv run a.py"]));
        assert_eq!(b.command(), "cargo run");
        // Emptied: filled again.
        b.set_command("");
        b.follow(&mem("~/b", &["npm start"]));
        assert_eq!(b.command(), "npm start");
        // A picked folder stays put while the default moves.
        b.set_folder("~/c");
        b.follow(&mem("~/a", &[]));
        assert_eq!(b.folder_or("~/a"), "~/c");
        b.follow_default();
        b.follow(&mem("~/a", &["uv run a.py"]));
        assert_eq!(b.folder_or("~/a"), "~/a");
    }
}
