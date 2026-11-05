//! `fileselect.handler = external`: an `<input type=file>` asks the command in
//! `fileselect.single_file.command` / `multiple_files.command` / `folder.command` instead
//! of the system's open panel (CEF's `DialogHandler::on_file_dialog`, answered with the
//! paths the picker wrote), and `prompt-fileselect-external` (`<Alt-e>` in a download
//! location prompt) picks the folder to save into with `folder.command`. Folder uploads
//! and save dialogs keep the system panel.
//! The picker runs on a thread; its answer comes back with `call_on_main`.

use super::*;
use ermine_core::fileselect::{self as picker, Mode};
use std::sync::atomic::{AtomicBool, Ordering};

/// `fileselect.handler == external`, for `on_file_dialog` (which must answer at once
/// whether it takes the dialog, and may run while the shell is borrowed).
static EXTERNAL: AtomicBool = AtomicBool::new(false);

/// The config changed: keep the handler choice for the CEF callback.
pub(super) fn sync(config: &ermine_core::config::Config) {
    EXTERNAL.store(
        config.get_string("fileselect.handler") == "external",
        Ordering::Relaxed,
    );
}

wrap_dialog_handler! {
    pub(super) struct ErmineDialogHandler;

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> ::std::os::raw::c_int {
            // Folder uploads (`webkitdirectory`) keep the system panel: answered with a
            // folder, Chromium's folder upload never completed and the page's file chooser
            // stayed busy (verified 1.4); save dialogs are Chromium's too.
            let mode = match mode {
                FileDialogMode::OPEN => Mode::SingleFile,
                FileDialogMode::OPEN_MULTIPLE => Mode::MultipleFiles,
                _ => return 0,
            };
            let Some(cb) = callback else { return 0 };
            if !EXTERNAL.load(Ordering::Relaxed) {
                return 0;
            }
            let cb = ThreadSafe(cb.clone());
            shell_call(move |s| {
                s.choose_files(mode, move |_, paths| {
                    if paths.is_empty() {
                        cb.0.cancel();
                    } else {
                        let mut list = CefStringList::new();
                        for p in &paths {
                            list.append(p);
                        }
                        cb.0.cont(Some(&mut list));
                    }
                })
            });
            1
        }
    }
}

impl Shell {
    /// Run the picker for `mode`; `done` gets the chosen paths that exist (none when it
    /// failed or nothing was chosen).
    pub(super) fn choose_files(
        &mut self,
        mode: Mode,
        done: impl FnOnce(&mut Shell, Vec<String>) + Send + 'static,
    ) {
        let command = self.core.config.get_str_list(mode.setting());
        if command.is_empty() {
            self.error(format!("{} is empty", mode.setting()));
            return done(self, Vec::new());
        }
        // A new 0600 file in Ermine's runtime directory, never an existing one: in a
        // shared /tmp another user could have planted a link or a file of their own.
        let tmp = match crate::process::private_file("fileselect-") {
            Ok(p) => p,
            Err(e) => {
                self.error(e);
                return done(self, Vec::new());
            }
        };
        let home = std::env::var("HOME").unwrap_or_default();
        let (argv, from_stdout) = picker::argv(&command, &tmp.to_string_lossy(), &home);
        let path = crate::process::editor_path();
        tracing::info!(
            "fileselect: running the picker {}",
            crate::process::program_name(&argv[0])
        );
        std::thread::spawn(move || {
            let mut c = std::process::Command::new(&argv[0]);
            c.args(&argv[1..])
                .env("PATH", path)
                .stdin(std::process::Stdio::null());
            crate::process::scrub_env(&mut c);
            let out = c.output();
            let text = match out {
                Ok(o) if from_stdout => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
                Ok(_) => std::fs::read_to_string(&tmp)
                    .map_err(|e| format!("Failed to open tempfile {} ({e})!", tmp.display())),
                Err(e) => Err(format!("Error while spawning {}: {e}", argv[0])),
            };
            let _ = std::fs::remove_file(&tmp);
            call_on_main(move |s| {
                let paths = match text {
                    Ok(text) => {
                        let exists = |p: &str, dir: bool| {
                            let p = std::path::Path::new(p);
                            if dir { p.is_dir() } else { p.exists() }
                        };
                        let (paths, errors) = picker::selection(&text, mode, exists);
                        for e in errors {
                            s.error(e);
                        }
                        paths
                    }
                    Err(e) => {
                        s.error(e);
                        Vec::new()
                    }
                };
                done(s, paths)
            });
        });
    }

    /// `prompt-fileselect-external`: the folder picker answers the download location
    /// prompt (qutebrowser's, for its filename prompts).
    pub(super) fn cmd_prompt_fileselect_external(&mut self) {
        let title = match &self.active_prompt {
            Some(p)
                if matches!(p.kind, PromptKind::Text { .. })
                    && p.title.starts_with(downloads::LOCATION_PROMPT) =>
            {
                p.title.clone()
            }
            Some(_) => {
                return self.error(
                    "Can only launch external fileselect for a download location prompt".into(),
                );
            }
            None => return self.error("No prompt active".into()),
        };
        self.choose_files(Mode::Folder, move |s, folders| {
            let Some(folder) = folders.into_iter().next() else {
                return s.info("No folder chosen.".into());
            };
            if s.active_prompt.as_ref().is_some_and(|p| p.title == title) {
                s.prompt_accept(Some(format!("{}/", folder.trim_end_matches('/'))));
            }
        });
    }
}
