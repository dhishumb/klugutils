//! The window's settings: `config.toml` read at start and again when it
//! changes on disk (checked every [`CHECK_EVERY`]), applied to the
//! window and to sessions opened afterwards, and written one value at a
//! time by Settings, `xx` and the side panel's Names toggle
//! (`earwig_core::config`).
//!
//! `window.json`'s two choices moved here in 0.3.2: how projects are
//! named (`name_projects_by` became `project_names`, read once from the
//! old file when `config.toml` is first written) and whether the shell
//! proxy comes back at start (`shell_proxy_at_start`; whether it was on
//! last time is still state, in `window.json`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use earwig_core::config::{self, Config, Theme};
use earwig_core::{ProjectNaming, SessionOptions};

use super::EarwigApp;

/// How often the file is checked for changes made by hand.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(2);

/// The config in effect and where it lives.
#[derive(Debug, Default)]
pub(crate) struct Conf {
    /// `None`: nothing is read or written (tests).
    pub path: Option<PathBuf>,
    pub cfg: Config,
    /// The one line about lines that were ignored.
    pub problem: Option<String>,
    stamp: Option<(u64, SystemTime)>,
    checked: Option<Instant>,
    /// The theme last applied (`None`: none yet; System is egui's own).
    theme: Option<Theme>,
}

impl Conf {
    /// Read `path` (defaults when there is no file).
    pub(crate) fn at(path: PathBuf) -> Conf {
        let mut c = Conf {
            path: Some(path),
            ..Conf::default()
        };
        c.read();
        c
    }

    fn read(&mut self) {
        let Some(p) = &self.path else {
            return;
        };
        let loaded = config::load(p);
        self.problem = loaded.message();
        self.cfg = loaded.config;
        self.stamp = config::stamp(p);
        self.checked = Some(Instant::now());
    }

    /// Read the file again when it changed since it was read (at most
    /// every [`CHECK_EVERY`]). True when it was read.
    pub(crate) fn reload_if_changed(&mut self) -> bool {
        let Some(p) = &self.path else {
            return false;
        };
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return false;
        }
        self.checked = Some(Instant::now());
        if config::stamp(p) == self.stamp {
            return false;
        }
        self.read();
        true
    }

    /// Set option `name` to its value in `cfg`: in effect now, and in the
    /// file (that line only). The reason when the file could not be
    /// written; the setting holds for this run either way.
    pub(crate) fn set(&mut self, name: &str, cfg: Config) -> Result<(), String> {
        let value = cfg
            .value_text(name)
            .ok_or_else(|| format!("no option {name}"))?;
        self.cfg = cfg;
        let Some(p) = &self.path else {
            return Ok(());
        };
        let r = config::write_value(p, name, &value)
            .map_err(|e| format!("{} not saved: {e}", p.display()));
        // Our own write is not a change made by hand.
        let again = config::load(p);
        self.problem = again.message();
        self.stamp = config::stamp(p);
        r
    }

    /// The theme to apply now, when it changed since the last one.
    pub(crate) fn theme_change(&mut self) -> Option<Theme> {
        let t = self.cfg.theme;
        // System at start: egui follows the system already.
        if self.theme.is_none() && t == Theme::System {
            self.theme = Some(t);
            return None;
        }
        (self.theme != Some(t)).then(|| {
            self.theme = Some(t);
            t
        })
    }
}

/// `window.json`'s project naming (`name_projects_by`), for the one move
/// into `config.toml`.
fn window_json_naming(text: &str) -> Option<ProjectNaming> {
    let v = serde_json::from_str::<serde_json::Value>(text).ok()?;
    ProjectNaming::parse(v.get("name_projects_by")?.as_str()?)
}

/// At the window's start, before the config is read: when there is no
/// `config.toml`, write the template, with `window.json`'s project
/// naming in it when that was not the default. Never touches a file that
/// exists; failures are quiet (the defaults hold).
pub(crate) fn first_start(config_path: &Path, window_json: &Path) {
    if config_path.exists() {
        return;
    }
    if config::ensure_template(config_path).is_err() {
        return;
    }
    let naming = std::fs::read_to_string(window_json)
        .ok()
        .and_then(|t| window_json_naming(&t));
    if let Some(n) = naming.filter(|n| *n != ProjectNaming::default()) {
        let _ = config::write_value(config_path, "project_names", &format!("\"{}\"", n.as_str()));
    }
}

impl EarwigApp {
    /// Session options as the settings say (poll interval, redaction).
    pub(crate) fn session_options(&self) -> SessionOptions {
        let c = &self.conf.cfg;
        SessionOptions {
            poll_interval: Duration::from_millis(c.poll_interval_ms),
            reveal_secrets: !c.redact_secrets,
            ..SessionOptions::default()
        }
    }

    /// Put the settings in effect: the window's (theme, bars, names, time
    /// column) at once, the sessions' (poll interval, redaction) for the
    /// sessions opened from now on.
    pub(crate) fn apply_config(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.conf.theme_change() {
            ctx.set_theme(match t {
                Theme::System => egui::ThemePreference::System,
                Theme::Dark => egui::ThemePreference::Dark,
                Theme::Light => egui::ThemePreference::Light,
            });
        }
        let c = self.conf.cfg.clone();
        self.picker.set_naming(c.project_names);
        let relative = c.time_format == config::TimeFormat::Relative;
        // Only when it changed: a tab's own "Sample for" stays otherwise.
        let secs_changed = self.applied_secs != c.profile_seconds;
        for s in &mut self.sessions {
            s.set_bars_hidden(c.hide_bars);
            s.set_relative_time(relative);
            s.set_own_packages(&c.profile_own_packages);
            s.set_step_labels(&c.profile_step_labels);
            s.set_step_functions(&c.profile_step_functions);
            if secs_changed {
                s.profile_mut().set_default_secs(c.profile_seconds);
            }
        }
        self.applied_secs = c.profile_seconds;
        let mut restart = self.session_options();
        restart.in_process = earwig_core::InProcessOptions::ON;
        for s in &mut self.sessions {
            s.set_restart_options(restart.clone());
        }
    }

    /// A new session's view, set up as the settings say.
    pub(crate) fn configure(&self, v: &mut earwig_ui::SessionView) {
        let c = &self.conf.cfg;
        v.set_bars_hidden(c.hide_bars);
        v.set_relative_time(c.time_format == config::TimeFormat::Relative);
        v.profile_mut().set_default_secs(c.profile_seconds);
        v.set_own_packages(&c.profile_own_packages);
        v.set_step_labels(&c.profile_step_labels);
        v.set_step_functions(&c.profile_step_functions);
        let mut restart = self.session_options();
        restart.in_process = earwig_core::InProcessOptions::ON;
        v.set_restart_options(restart);
    }

    /// Change one setting (Settings, `xx`, the Names toggle) and apply it.
    pub(crate) fn change_setting(&mut self, name: &str, cfg: Config, ctx: &egui::Context) {
        if let Err(e) = self.conf.set(name, cfg) {
            self.say(super::Said::Bad, e);
        }
        self.apply_config(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_json_naming_moves_into_a_new_config_once() {
        let dir = std::env::temp_dir().join(format!("earwig-conf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        let win = dir.join("window.json");
        std::fs::write(
            &win,
            r#"{"collapsed_groups":[],"tool_open":null,"name_projects_by":"package","shell_proxy":true}"#,
        )
        .unwrap();
        first_start(&cfg, &win);
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.starts_with("# earwig configuration"), "{text}");
        assert!(text.contains("\nproject_names = \"package\"\n"), "{text}");
        assert_eq!(
            config::load(&cfg).config.project_names,
            ProjectNaming::Package
        );
        // Read once: a config that exists is never touched again, even
        // when window.json says otherwise.
        std::fs::write(&cfg, "# mine\n").unwrap();
        first_start(&cfg, &win);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "# mine\n");
        // The default (folder) writes the template alone.
        std::fs::remove_file(&cfg).unwrap();
        std::fs::write(&win, r#"{"name_projects_by":"folder"}"#).unwrap();
        first_start(&cfg, &win);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), config::template());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_line_keeps_the_window_on_defaults_with_one_message() {
        let dir = std::env::temp_dir().join(format!("earwig-conf-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        std::fs::write(&p, "hide_bars = maybe\ntheme = \"dark\"\n").unwrap();
        let c = Conf::at(p.clone());
        assert!(!c.cfg.hide_bars);
        assert_eq!(c.cfg.theme, Theme::Dark);
        assert_eq!(
            c.problem.as_deref(),
            Some(
                "config.toml line 1 ignored (hide_bars: \"maybe\" is not a value (true, false, \
                 a number or \"text\")); that option keeps its default."
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
