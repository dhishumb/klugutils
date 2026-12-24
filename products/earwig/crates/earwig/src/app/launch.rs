//! Starting a program from the window (the run box, `:run`, `earwig open
//! FOLDER`): in a project folder, with the environment a terminal there
//! would give it, and with the foundation "Restart under earwig" gives
//! (output read, earwig's helpers loaded, Node's inspector open), so
//! profiling and reading requests inside the app need no restart later.
//!
//! The line is split by `earwig_core::start` (leading `NAME=value` words
//! are that run's environment; their values are never shown, logged,
//! put in a title or written). The environment is earwig's own when a
//! terminal started earwig, else the login shell's laid over it
//! (`earwig_core::login_env`). Folders and commands are remembered in
//! `projects.json` (`projects.rs`).

use std::path::{Path, PathBuf};

use earwig_core::start;
use earwig_core::{AppCategory, NoticeLevel, Session};
use earwig_ui::{FolderChoice, RunMemory, SessionView};

use super::{EarwigApp, Said};

/// `/Users/me/x` as `~/x`.
pub(crate) fn tilde(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix(&home) {
        Some("") if !home.is_empty() => "~".into(),
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_string(),
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The folder earwig was started in (the home folder when that is `/`,
/// as a start from the Dock or Finder gives).
pub(crate) fn start_folder() -> String {
    match std::env::current_dir() {
        Ok(d) if d != Path::new("/") => d.to_string_lossy().into_owned(),
        _ => home()
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into()),
    }
}

impl EarwigApp {
    /// Session options for a program earwig starts: the settings' (poll
    /// interval, redaction) with earwig's helpers inside the program. The
    /// run box and "Restart under earwig" both start from these.
    pub(crate) fn launch_options(&self) -> earwig_core::SessionOptions {
        earwig_core::SessionOptions {
            in_process: earwig_core::InProcessOptions {
                helpers_dir: self.helpers_dir.clone(),
                ..earwig_core::InProcessOptions::ON
            },
            ..self.session_options()
        }
    }

    /// The folder the run box shows until one is typed or picked: the
    /// project selected in the list, else the open session's, else the
    /// last one used, else the folder earwig was started in.
    pub(crate) fn default_run_folder(&mut self) -> String {
        let selected = self.picker.selected_pids();
        let from_list = self
            .picker
            .listeners()
            .iter()
            .filter(|l| selected.contains(&l.pid))
            .filter_map(|l| l.app.as_ref())
            .filter(|a| a.category == AppCategory::Project)
            .find_map(|a| a.project_root.clone());
        if let Some(d) = from_list {
            return tilde(&d);
        }
        if let Some(d) = self.sessions.get(self.active).and_then(|s| s.project_dir()) {
            return tilde(d);
        }
        if let Some(f) = self.projects.folders().first() {
            return tilde(&f.dir);
        }
        tilde(&self.start_dir)
    }

    /// `folder` as the store keys it (absolute, resolved), when it is one.
    fn folder_key(folder: &str) -> Option<String> {
        start::resolve_folder(folder, home().as_deref())
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// What the run box needs this frame.
    pub(crate) fn run_memory(&mut self) -> RunMemory {
        let default_folder = self.default_run_folder();
        let shown = self.picker.run().folder_or(&default_folder).to_string();
        let commands = Self::folder_key(&shown)
            .map(|k| self.projects.commands(&k))
            .unwrap_or_default();
        let recent: Vec<FolderChoice> = self
            .projects
            .folders()
            .iter()
            .map(|f| FolderChoice {
                folder: tilde(&f.dir),
                name: Path::new(&f.dir)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned()),
            })
            .collect();
        let naming = self.picker.naming();
        let mut projects: Vec<FolderChoice> = Vec::new();
        for a in self
            .picker
            .listeners()
            .iter()
            .filter_map(|l| l.app.as_ref())
        {
            let Some(root) = a.project_root.as_deref() else {
                continue;
            };
            if a.category != AppCategory::Project {
                continue;
            }
            let folder = tilde(root);
            if !projects.iter().any(|p| p.folder == folder) {
                projects.push(FolderChoice {
                    folder,
                    name: Some(a.display_title(naming).to_string()),
                });
            }
        }
        RunMemory {
            default_folder,
            recent,
            projects,
            commands,
        }
    }

    /// The folder `:run` starts in: the open session's project, else the
    /// run box's.
    pub(crate) fn command_run_folder(&mut self) -> String {
        if let Some(d) = self.sessions.get(self.active).and_then(|s| s.project_dir()) {
            return tilde(d);
        }
        let default = self.default_run_folder();
        self.picker.run().folder_or(&default).to_string()
    }

    /// The last command run in `folder`, with the names it set.
    pub(crate) fn last_command(&mut self, folder: &str) -> Option<earwig_ui::RunBefore> {
        let key = Self::folder_key(folder)?;
        self.projects.commands(&key).into_iter().next()
    }

    /// Start `line` in `folder` (as typed: `~/…`). Problems go to the
    /// window's error line, with no value of the line in them.
    pub(crate) fn launch(&mut self, folder: &str, line: &str) {
        self.error = None;
        let dir = match start::resolve_folder(folder, home().as_deref()) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.login.prefetch();
        let base = self.login.base();
        let plan = match start::plan(&dir, line, base.env) {
            Ok(p) => p,
            Err(e) if e.ends_with("not found on PATH") => {
                self.error = Some(format!("{e} ({})", base.note));
                return;
            }
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let mut opts = self.launch_options();
        // Opt-in: only this program gets the proxy and CA variables;
        // nothing system-wide changes.
        opts.proxy = self
            .picker
            .decrypt_https()
            .then(earwig_core::proxy::ProxyOptions::default);
        // Node's inspector on 127.0.0.1 in every node process of it, so
        // its JavaScript can be profiled per call without a restart.
        opts.profile.node_inspect = true;
        let shown = tilde(&dir.to_string_lossy());
        let mut note = format!("started in {shown}; {}", base.note);
        if let Some(why) = plan.shell {
            note.push_str(&format!(
                "; through /bin/sh because {why} (macOS keeps earwig's interposer out of \
                 what /bin/sh starts; Python gets it back through earwig's agent)"
            ));
        }
        let level = if base.failed {
            NoticeLevel::Warn
        } else {
            NoticeLevel::Info
        };
        match Session::start_in(&plan, opts, Some((level, note))) {
            Ok(s) => {
                let mut view = SessionView::new(s);
                view.set_naming(self.picker.naming());
                view.set_project_dir(&dir.to_string_lossy());
                self.push_session(view);
                self.picker.run_mut().follow_default();
                if plan.has_secret_argument() {
                    self.say(
                        Said::Note,
                        "not remembered: an argument looks like it carries a secret",
                    );
                } else if let Err(e) =
                    self.projects
                        .remember(&dir.to_string_lossy(), &plan.remembered(), &plan.names)
                {
                    self.say(Said::Bad, e);
                }
            }
            Err(e) => self.error = Some(format!("{}: {e}", plan.display())),
        }
    }
}
