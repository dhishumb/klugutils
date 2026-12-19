//! The side panel: the listening apps (most of the height) and, folded
//! at the bottom, the secondary tools: run a command, open an exported
//! session, the shell proxy. Which groups and which tool are open is
//! remembered in `window.json` in earwig's data directory.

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

/// The remembered state as JSON: `{"collapsed_groups": ["tool", ...],
/// "tool_open": "run"}`.
fn prefs_json(collapsed: &[AppCategory], tool: Option<SideTool>) -> String {
    serde_json::json!({
        "collapsed_groups": collapsed.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
        "tool_open": tool.map(SideTool::as_str),
    })
    .to_string()
}

/// The state in `text`; names it does not know are skipped. `None` when
/// it is not such JSON.
fn parse_prefs(text: &str) -> Option<(Vec<AppCategory>, Option<SideTool>)> {
    let v = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let groups = v
        .get("collapsed_groups")?
        .as_array()?
        .iter()
        .filter_map(|g| g.as_str().and_then(AppCategory::parse))
        .collect();
    let tool = v
        .get("tool_open")
        .and_then(|t| t.as_str())
        .and_then(SideTool::parse);
    Some((groups, tool))
}

impl EarwigApp {
    fn prefs_json(&self) -> String {
        prefs_json(&self.picker.collapsed_groups(), self.tool_open)
    }

    /// Restore the groups' folding and the open tool. Nothing is written
    /// until the user changes one of them.
    pub(crate) fn load_prefs(&mut self) {
        let Some(path) = &self.prefs.path else {
            return;
        };
        if let Some((groups, tool)) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| parse_prefs(&t))
        {
            self.picker.set_collapsed_groups(groups);
            self.tool_open = tool;
        }
        self.prefs.saved = self.prefs_json();
    }

    /// Write the state when it changed (a small file, rarely).
    fn save_prefs(&mut self) {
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
        let groups = [AppCategory::App, AppCategory::System];
        let text = prefs_json(&groups, Some(SideTool::Shells));
        assert_eq!(
            parse_prefs(&text),
            Some((groups.to_vec(), Some(SideTool::Shells)))
        );
        assert_eq!(
            parse_prefs(r#"{"collapsed_groups": ["tool", "gadgets"], "tool_open": "nope"}"#),
            Some((vec![AppCategory::Tool], None))
        );
        // Nothing folded is remembered too (not the default).
        assert_eq!(parse_prefs(&prefs_json(&[], None)), Some((vec![], None)));
        assert_eq!(parse_prefs("not json"), None);
    }
}
