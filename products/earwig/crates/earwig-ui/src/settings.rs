//! The Settings window: every option of `config.toml`
//! (`earwig_core::config`), each a control, applied as it changes. The
//! window changes the file's line for that option only; the file stays
//! the user's, comments and order included. A line the file has that
//! earwig could not read is named at the top.

use std::path::Path;

use earwig_core::ProjectNaming;
use earwig_core::config::{
    Config, POLL_INTERVAL_MS, PROFILE_SECONDS, ShellProxyAtStart, Theme, TimeFormat,
};
use egui::{Context, RichText, Ui};

use crate::theme::Tone;

/// The Settings window's state while it is open.
#[derive(Clone, Debug)]
pub struct SettingsView {
    /// What the controls show (the config as last applied, plus edits).
    edit: Config,
    /// A number box is being dragged: write the file when it lets go.
    dragging: Option<&'static str>,
    /// When it was opened ([`crate::keys::tick`]): Esc order.
    pub opened_at: u64,
}

impl SettingsView {
    pub fn new(cfg: &Config) -> Self {
        SettingsView {
            edit: cfg.clone(),
            dragging: None,
            opened_at: crate::keys::tick(),
        }
    }

    /// Draw it. `cfg` is the config in effect (the file changed by hand
    /// shows here at once); `path` where it lives (`None`: not saved, as
    /// in tests); `problem` the line about ignored lines. Returns the
    /// option changed (its name) with the new config, and whether the
    /// window is still open.
    pub fn show(
        &mut self,
        ctx: &Context,
        cfg: &Config,
        path: Option<&Path>,
        problem: Option<&str>,
    ) -> (Option<(&'static str, Config)>, bool) {
        if self.dragging.is_none() {
            self.edit = cfg.clone();
        }
        let mut open = true;
        let mut changed = None;
        let screen = ctx.content_rect();
        egui::Window::new("Settings")
            .id(egui::Id::new("earwig-settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width((screen.width() - 80.0).clamp(320.0, 560.0))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| changed = self.body(ui, path, problem));
        (changed, open)
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        path: Option<&Path>,
        problem: Option<&str>,
    ) -> Option<(&'static str, Config)> {
        if let Some(p) = problem {
            ui.add(egui::Label::new(RichText::new(p).color(Tone::Warn.of(ui))).wrap());
            ui.add_space(4.0);
        }
        let before = self.edit.clone();
        let mut drag: Option<&'static str> = None;
        let e = &mut self.edit;
        section(ui, "Window");
        egui::Grid::new("settings-window")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Title bar and tab strips");
                ui.checkbox(&mut e.hide_bars, "Hidden")
                    .on_hover_text("more room for the tables; xx toggles it");
                ui.end_row();
                ui.label("Theme");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut e.theme, Theme::System, "System");
                    ui.radio_value(&mut e.theme, Theme::Dark, "Dark");
                    ui.radio_value(&mut e.theme, Theme::Light, "Light");
                });
                ui.end_row();
                ui.label("Time column");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut e.time_format, TimeFormat::Clock, "Clock")
                        .on_hover_text("14:03:07.120");
                    ui.radio_value(&mut e.time_format, TimeFormat::Relative, "Relative")
                        .on_hover_text("12s ago");
                });
                ui.end_row();
                ui.label("Project names");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut e.project_names, ProjectNaming::Folder, "Folder");
                    ui.radio_value(&mut e.project_names, ProjectNaming::Package, "Package");
                });
                ui.end_row();
            });
        section(ui, "Sessions");
        egui::Grid::new("settings-sessions")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Secrets in traffic");
                ui.checkbox(&mut e.redact_secrets, "Redacted")
                    .on_hover_text(
                        "credentials show as [redacted, N chars]; applies to sessions opened \
                     after the change",
                    );
                ui.end_row();
                ui.label("Poll sockets every");
                let (lo, hi) = POLL_INTERVAL_MS;
                let r = ui
                    .add(
                        egui::DragValue::new(&mut e.poll_interval_ms)
                            .range(lo..=hi)
                            .speed(10)
                            .suffix(" ms"),
                    )
                    .on_hover_text("sessions opened after the change");
                if r.dragged() {
                    drag = Some("poll_interval_ms");
                }
                ui.end_row();
                ui.label("Profile: sample for");
                let (lo, hi) = PROFILE_SECONDS;
                let r = ui.add(
                    egui::DragValue::new(&mut e.profile_seconds)
                        .range(lo..=hi)
                        .suffix(" s"),
                );
                if r.dragged() {
                    drag = Some("profile_seconds");
                }
                ui.end_row();
            });
        section(ui, "HTTPS proxy for my shells");
        ui.horizontal(|ui| {
            ui.label("At start");
            ui.radio_value(
                &mut e.shell_proxy_at_start,
                ShellProxyAtStart::Last,
                "As when earwig quit",
            );
            ui.radio_value(&mut e.shell_proxy_at_start, ShellProxyAtStart::Off, "Off");
        });
        ui.add_space(8.0);
        ui.separator();
        match path {
            Some(p) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Saved in").weak().small());
                    ui.add(
                        egui::Label::new(
                            RichText::new(p.display().to_string()).monospace().small(),
                        )
                        .selectable(true),
                    );
                });
                ui.label(
                    RichText::new(
                        "Every option is a commented line there; a change here rewrites only \
                         that option's line.",
                    )
                    .weak()
                    .small(),
                );
            }
            None => {
                ui.label(RichText::new("Not saved (no config file).").weak().small());
            }
        }
        // A drag writes once, when it lets go.
        let was = self.dragging.take();
        self.dragging = drag;
        if drag.is_some() {
            return None;
        }
        if let Some(name) = was {
            return Some((name, self.edit.clone()));
        }
        self.edit
            .changed(&before)
            .first()
            .map(|n| (*n, self.edit.clone()))
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong());
}
