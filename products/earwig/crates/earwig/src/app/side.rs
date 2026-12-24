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
            SideTool::Run => "start a program in a project folder, as a restart would",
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
    /// The This call pane's `?` text was open (closed by default).
    pub call_help_open: bool,
    /// The This call pane's sub-tab (Summary by default).
    pub call_tab: CallTab,
}

use earwig_ui::detail::profile::CallTab;

/// The remembered state as JSON: `{"collapsed_groups": ["tool", ...],
/// "tool_open": "run", "shell_proxy": false}`. (`name_projects_by`, until
/// 0.3.1, moved to `config.toml`'s `project_names`; an old file's is read
/// once, by `conf::first_start`, and no longer written.)
fn prefs_json(r: &Remembered) -> String {
    serde_json::json!({
        "collapsed_groups": r.collapsed.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
        "tool_open": r.tool.map(SideTool::as_str),
        "shell_proxy": r.shell_proxy,
        "call_help_open": r.call_help_open,
        "call_tab": r.call_tab.as_str(),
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
    // 0.11's "profile_guide_hidden" and "profile_open" (the pane before
    // its sub-tabs) are not read: the pane starts on Summary, `?` closed.
    let call_help_open = v
        .get("call_help_open")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let call_tab = v
        .get("call_tab")
        .and_then(|t| t.as_str())
        .and_then(CallTab::parse)
        .unwrap_or_default();
    Some(Remembered {
        collapsed,
        tool,
        shell_proxy,
        call_help_open,
        call_tab,
    })
}

impl EarwigApp {
    fn remembered(&self) -> Remembered {
        Remembered {
            collapsed: self.picker.collapsed_groups(),
            tool: self.tool_open,
            shell_proxy: self.shells.want_on,
            call_help_open: self.call_help_open,
            call_tab: self.call_tab,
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
            self.call_help_open = r.call_help_open;
            self.call_tab = r.call_tab;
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
        // colour; a click shows them. A program started here is marked on
        // every process of it (`uv run` and the Python server it started).
        let visuals = ui.visuals().clone();
        let open: Vec<(u32, Option<egui::Color32>)> = self
            .sessions
            .iter()
            .filter(|s| s.is_running() && s.session().pid() != 0)
            .flat_map(|s| {
                let c = Some(s.state_tone().0.color(&visuals));
                let mut pids = s.session().member_pids();
                if pids.is_empty() {
                    pids.push(s.session().pid());
                }
                pids.into_iter().map(move |p| (p, c))
            })
            .collect();
        self.picker.set_open_sessions(open);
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
                        // Read in the background while the box is open,
                        // so Run does not wait for it.
                        self.login.prefetch();
                        let mem = self.run_memory();
                        if let Some(a) = self.picker.run_box(ui, &mem) {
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
            call_help_open: true,
            call_tab: CallTab::Flame,
        };
        assert_eq!(parse_prefs(&prefs_json(&r)), Some(r.clone()));
        assert!(prefs_json(&r).contains(r#""call_tab":"flame_graph""#));
        // An unknown sub-tab is the default; 0.11's keys are not read.
        assert_eq!(
            parse_prefs(
                r#"{"collapsed_groups": [], "call_tab": "nope", "profile_guide_hidden": false,
                    "profile_open": ["functions"]}"#
            )
            .map(|r| (r.call_tab, r.call_help_open)),
            Some((CallTab::Summary, false))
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
