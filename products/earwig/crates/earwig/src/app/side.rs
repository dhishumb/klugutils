//! The side panel: the listening apps (most of the height) and, folded
//! at the bottom, the secondary tools: run a command, open an exported
//! session, the shell proxy. Which groups and which tool are open, and
//! whether the shell proxy was on, is remembered in `window.json` in
//! earwig's data directory; how projects are named is a setting
//! (`project_names` in `config.toml`, see `conf.rs`).

use std::path::PathBuf;

use earwig_core::AppCategory;
use earwig_ui::{SideSection, side_section};
use egui::Ui;

use super::EarwigApp;

/// A folding tool section at the bottom of the side panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SideTool {
    Run,
    OpenExport,
    Shells,
}

impl SideTool {
    const ALL: [SideTool; 3] = [SideTool::Run, SideTool::OpenExport, SideTool::Shells];

    fn as_str(self) -> &'static str {
        match self {
            SideTool::Run => "run",
            SideTool::OpenExport => "open",
            SideTool::Shells => "shells",
        }
    }

    fn parse(s: &str) -> Option<SideTool> {
        SideTool::ALL.into_iter().find(|t| t.as_str() == s)
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            SideTool::Run => "Run a command",
            SideTool::OpenExport => "Open an exported session",
            SideTool::Shells => "Shell proxy",
        }
    }

    fn description(self) -> &'static str {
        match self {
            SideTool::Run => "start a program under earwig, output included",
            SideTool::OpenExport => "reopen a saved earwig-….json",
            SideTool::Shells => "decrypt HTTPS of commands in your terminals",
        }
    }
}

/// Where the side panel's state is saved, and what was saved last.
#[derive(Debug, Default)]
pub(crate) struct Prefs {
    path: Option<PathBuf>,
    saved: String,
}

impl Prefs {
    pub(crate) fn at(path: PathBuf) -> Prefs {
        Prefs {
            path: Some(path),
            saved: String::new(),
        }
    }
}

/// What the window remembers in `window.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Remembered {
    pub collapsed: Vec<AppCategory>,
    pub tool: Option<SideTool>,
    /// "HTTPS proxy for my shells" was on (started again at launch unless
    /// `shell_proxy_at_start` is off).
    pub shell_proxy: bool,
    /// The Profile pane's "how to read this" was hidden.
    pub profile_guide_hidden: bool,
    /// The Profile pane's sections that were open (bits of
    /// `earwig_ui::detail::profile::SECTION_*`).
    pub profile_open: u8,
}

/// The Profile pane's sections by the names `window.json` keeps.
const PROFILE_SECTIONS: [(&str, u8); 3] = [
    ("call_path", earwig_ui::detail::profile::SECTION_PATH),
    ("functions", earwig_ui::detail::profile::SECTION_FUNCTIONS),
    ("flame_graph", earwig_ui::detail::profile::SECTION_FLAME),
];

/// The remembered state as JSON: `{"collapsed_groups": ["tool", ...],
/// "tool_open": "run", "shell_proxy": false}`. (`name_projects_by`, until
/// 0.3.1, moved to `config.toml`'s `project_names`; an old file's is read
/// once, by `conf::first_start`, and no longer written.)
fn prefs_json(r: &Remembered) -> String {
    serde_json::json!({
        "collapsed_groups": r.collapsed.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
        "tool_open": r.tool.map(SideTool::as_str),
        "shell_proxy": r.shell_proxy,
        "profile_guide_hidden": r.profile_guide_hidden,
        "profile_open": PROFILE_SECTIONS
            .iter()
            .filter(|(_, b)| r.profile_open & b != 0)
            .map(|(n, _)| *n)
            .collect::<Vec<_>>(),
    })
    .to_string()
}

/// The state in `text`; names it does not know are skipped, missing keys
/// keep their defaults. `None` when it is not such JSON.
fn parse_prefs(text: &str) -> Option<Remembered> {
    let v = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let collapsed = v
        .get("collapsed_groups")?
        .as_array()?
        .iter()
        .filter_map(|g| g.as_str().and_then(AppCategory::parse))
        .collect();
    let tool = v
        .get("tool_open")
        .and_then(|t| t.as_str())
        .and_then(SideTool::parse);
    let shell_proxy = v
        .get("shell_proxy")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let profile_guide_hidden = v
        .get("profile_guide_hidden")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let profile_open = v
        .get("profile_open")
        .and_then(|o| o.as_array())
        .map(|o| {
            o.iter()
                .filter_map(|n| n.as_str())
                .filter_map(|n| PROFILE_SECTIONS.iter().find(|(k, _)| *k == n))
                .fold(0, |acc, (_, b)| acc | b)
        })
        .unwrap_or(0);
    Some(Remembered {
        collapsed,
        tool,
        shell_proxy,
        profile_guide_hidden,
        profile_open,
    })
}

impl EarwigApp {
    fn remembered(&self) -> Remembered {
        Remembered {
            collapsed: self.picker.collapsed_groups(),
            tool: self.tool_open,
            shell_proxy: self.shells.want_on,
            profile_guide_hidden: self.guide_hidden,
            profile_open: self.profile_sections,
        }
    }

    fn prefs_json(&self) -> String {
        prefs_json(&self.remembered())
    }

    /// Restore the groups' folding, the open tool, the naming and the
    /// shell proxy's toggle. Nothing is written until the user changes one
    /// of them.
    pub(crate) fn load_prefs(&mut self) {
        let Some(path) = &self.prefs.path else {
            return;
        };
        if let Some(r) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| parse_prefs(&t))
        {
            self.picker.set_collapsed_groups(r.collapsed);
            self.tool_open = r.tool;
            self.shells.want_on = r.shell_proxy;
            self.guide_hidden = r.profile_guide_hidden;
            self.profile_sections = r.profile_open;
        }
        self.prefs.saved = self.prefs_json();
    }

    /// Write the state when it changed (a small file, rarely). The Names
    /// toggle is a setting: it changes `project_names` in `config.toml`.
    pub(crate) fn save_prefs(&mut self) {
        let naming = self.picker.naming();
        if naming != self.conf.cfg.project_names {
            let mut c = self.conf.cfg.clone();
            c.project_names = naming;
            if let Err(e) = self.conf.set("project_names", c) {
                self.say(super::Said::Bad, e);
            }
        }
        if self.prefs.path.is_none() {
            return;
        }
        let now = self.prefs_json();
        if now == self.prefs.saved {
            return;
        }
        if let Some(path) = &self.prefs.path {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, &now);
        }
        self.prefs.saved = now;
    }

    pub(crate) fn side_panel(&mut self, ui: &mut Ui) {
        // Running sessions are marked in the list, in their tab dot's
        // colour; a click shows them.
        let visuals = ui.visuals().clone();
        self.picker.set_open_sessions(
            self.sessions
                .iter()
                .filter(|s| s.is_running() && s.session().pid() != 0)
                .map(|s| (s.session().pid(), Some(s.state_tone().0.color(&visuals)))),
        );
        self.shells.tick(&self.sessions, ui.ctx());
        egui::Panel::bottom("side-tools")
            .resizable(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 4,
                bottom: 2,
            }))
            .show(ui, |ui| self.side_tools(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let mut hide = false;
            let action = self.picker.show_with(ui, |ui| {
                // ⏴: in egui's default fonts.
                if ui
                    .small_button("\u{23F4} Hide")
                    .on_hover_text("hide this panel (more room for the tables)")
                    .clicked()
                {
                    hide = true;
                }
            });
            if let Some(a) = action {
                self.handle(a);
            }
            if hide {
                self.side_open = false;
            }
        });
        self.save_prefs();
    }

    /// The folded tools: one open at a time, so they stay small.
    fn side_tools(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        for tool in SideTool::ALL {
            let open = self.tool_open == Some(tool);
            let status = match tool {
                SideTool::Shells => self.shells.status(),
                _ => None,
            };
            let header = SideSection {
                title: tool.title(),
                description: tool.description(),
                status,
            };
            if side_section(ui, &header, open).clicked() {
                self.tool_open = if open { None } else { Some(tool) };
            }
            if !open {
                continue;
            }
            ui.indent(tool.as_str(), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                match tool {
                    SideTool::Run => {
                        if let Some(a) = self.picker.run_box(ui) {
                            self.handle(a);
                        }
                    }
                    SideTool::OpenExport => self.open_export_box(ui),
                    SideTool::Shells => self.shells.show(ui, &mut self.sessions, &mut self.active),
                }
            });
            ui.add_space(4.0);
        }
    }

    fn open_export_box(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.open_path)
                    .hint_text("path to earwig-….json")
                    .desired_width((ui.available_width() - 52.0).max(60.0)),
            );
            if ui.button("Open").clicked() {
                let p = self.open_path.trim().to_string();
                self.open_export(&p);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_skip_unknown_names() {
        let r = Remembered {
            collapsed: vec![AppCategory::App, AppCategory::System],
            tool: Some(SideTool::Shells),
            shell_proxy: true,
            profile_guide_hidden: true,
            profile_open: earwig_ui::detail::profile::SECTION_PATH
                | earwig_ui::detail::profile::SECTION_FLAME,
        };
        assert_eq!(parse_prefs(&prefs_json(&r)), Some(r.clone()));
        assert!(prefs_json(&r).contains(r#""profile_open":["call_path","flame_graph"]"#));
        // An unknown section name is skipped.
        assert_eq!(
            parse_prefs(r#"{"collapsed_groups": [], "profile_open": ["functions", "nope"]}"#)
                .map(|r| r.profile_open),
            Some(earwig_ui::detail::profile::SECTION_FUNCTIONS)
        );
        // The naming moved to config.toml: no longer written here.
        assert!(!prefs_json(&r).contains("name_projects_by"));
        assert_eq!(
            parse_prefs(
                r#"{"collapsed_groups": ["tool", "gadgets"], "tool_open": "nope", "name_projects_by": "nickname"}"#
            ),
            Some(Remembered {
                collapsed: vec![AppCategory::Tool],
                ..Default::default()
            })
        );
        // An older file (no naming, no shell proxy, no guide) keeps the
        // defaults: the guide shows.
        assert_eq!(
            parse_prefs(r#"{"collapsed_groups": [], "tool_open": "run"}"#),
            Some(Remembered {
                tool: Some(SideTool::Run),
                ..Default::default()
            })
        );
        // Nothing folded is remembered too (not the default).
        let empty = Remembered::default();
        assert_eq!(parse_prefs(&prefs_json(&empty)), Some(empty));
        assert_eq!(parse_prefs("not json"), None);
    }
}
