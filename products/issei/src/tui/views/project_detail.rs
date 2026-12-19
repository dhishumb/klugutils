//! An app's fields (the projects page's Apps), the debugger ones in a group
//! at the end. The projects tree on the left is what picks the project
//! and the app; this tab is one list of fields: Enter edits or flips
//! the one under the cursor, Space flips `enabled`.

use crate::tui::keys::{Key, Table, k};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    model::{App, AppKind, AppRole, DebugKind, shell_join, shell_split},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

/// The editable fields, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Name,
    Dir,
    Kind,
    Role,
    Enabled,
    Sample,
    EnvTarget,
    PortKey,
    DefaultPort,
    Run,
    Test,
    Debug,
    DebugPre,
    DebugKind,
    DebugProgram,
    RequiredKeys,
    EnvPolicy,
    Venv,
    VenvActivate,
    NativeDebug,
}

/// Every editable field; `PromptId::AppField(i)` indexes this. The
/// first [`APP_FIELDS`] are the app, the rest its debugger.
pub(crate) const FIELDS: [Field; 20] = [
    Field::Name,
    Field::Dir,
    Field::Kind,
    Field::Role,
    Field::Enabled,
    Field::Sample,
    Field::EnvTarget,
    Field::PortKey,
    Field::DefaultPort,
    Field::Run,
    Field::Test,
    Field::RequiredKeys,
    Field::EnvPolicy,
    Field::Venv,
    Field::VenvActivate,
    Field::NativeDebug,
    Field::Debug,
    Field::DebugPre,
    Field::DebugKind,
    Field::DebugProgram,
];

/// Where the debugger group of [`FIELDS`] starts.
pub(crate) const APP_FIELDS: usize = 16;

impl Field {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Field::Name => "name",
            Field::Dir => "dir",
            Field::Kind => "kind",
            Field::Role => "role",
            Field::Enabled => "enabled",
            Field::Sample => "sample",
            Field::EnvTarget => "env target",
            Field::PortKey => "port key",
            Field::DefaultPort => "default port",
            Field::Run => "run",
            Field::Test => "test",
            Field::Debug => "debug",
            Field::DebugPre => "debug pre",
            Field::DebugKind => "debug kind",
            Field::DebugProgram => "debug program",
            Field::RequiredKeys => "required keys",
            Field::EnvPolicy => "env policy",
            Field::Venv => "venv",
            Field::VenvActivate => "venv activate",
            Field::NativeDebug => "native debug",
        }
    }

    pub(crate) fn get(self, a: &App) -> String {
        match self {
            Field::Name => a.name.clone(),
            Field::Dir => a.dir.display().to_string(),
            Field::Kind => a.kind.to_string(),
            Field::Role => a.role.to_string(),
            Field::Enabled => a.enabled.to_string(),
            Field::Sample => a
                .sample
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            Field::EnvTarget => a.env_target.display().to_string(),
            Field::PortKey => a.port_key.clone().unwrap_or_default(),
            Field::DefaultPort => a.default_port.map(|p| p.to_string()).unwrap_or_default(),
            Field::Run => shell_join(&a.run),
            Field::Test => shell_join(&a.test),
            Field::Debug => shell_join(&a.debug),
            Field::DebugPre => shell_join(&a.debug_pre),
            Field::DebugKind => a.debug_kind.to_string(),
            Field::DebugProgram => a.debug_program.clone().unwrap_or_default(),
            Field::RequiredKeys => a.required_keys.join(" "),
            Field::EnvPolicy => a.env_policy.map(|p| p.to_string()).unwrap_or_default(),
            Field::Venv => match &a.venv {
                crate::model::VenvSetting::Auto => String::new(),
                other => other.to_string(),
            },
            Field::VenvActivate => a.venv_activate.to_string(),
            Field::NativeDebug => a.native_debug.to_string(),
        }
    }

    /// Apply a typed value; an error names what was wrong.
    pub(crate) fn set(self, a: &mut App, v: &str) -> Result<(), String> {
        let v = v.trim();
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
        match self {
            Field::Name => a.name = v.to_string(),
            Field::Dir => a.dir = if v.is_empty() { ".".into() } else { v.into() },
            Field::Kind => a.kind = v.parse::<AppKind>()?,
            Field::Role => a.role = v.parse::<AppRole>()?,
            Field::Enabled => a.enabled = matches!(v, "true" | "yes" | "1" | "on"),
            Field::Sample => a.sample = opt(v).map(Into::into),
            Field::EnvTarget => {
                a.env_target = if v.is_empty() {
                    ".env".into()
                } else {
                    v.into()
                }
            }
            Field::PortKey => a.port_key = opt(v),
            Field::DefaultPort => {
                a.default_port = if v.is_empty() {
                    None
                } else {
                    Some(v.parse::<u16>().map_err(|e| format!("port: {e}"))?)
                }
            }
            Field::Run => a.run = shell_split(v),
            Field::Test => a.test = shell_split(v),
            Field::Debug => a.debug = shell_split(v),
            Field::DebugPre => a.debug_pre = shell_split(v),
            Field::DebugKind => a.debug_kind = v.parse::<DebugKind>()?,
            Field::DebugProgram => a.debug_program = opt(v),
            Field::RequiredKeys => {
                a.required_keys = v
                    .split([' ', ','])
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            }
            Field::EnvPolicy => {
                a.env_policy = if v.is_empty() || v == "inherit" {
                    None
                } else {
                    Some(v.parse::<crate::model::EnvPolicy>()?)
                }
            }
            Field::Venv => a.venv = v.parse().unwrap_or_default(),
            Field::VenvActivate => a.venv_activate = matches!(v, "true" | "yes" | "1" | "on"),
            Field::NativeDebug => a.native_debug = v.parse()?,
        }
        Ok(())
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Field::Kind => "node | python | rust | locust | custom",
            Field::Role => "service (opens a port) | task (exits 0)",
            Field::Enabled => "true | false",
            Field::Run | Field::Test | Field::Debug | Field::DebugPre => {
                "argv; placeholders {port} {debug_port} {env} {app_dir} {root} {target_dir}; leading KEY=value sets env"
            }
            Field::DebugKind => "node | debugpy | lldb | none",
            Field::RequiredKeys => "space-separated keys that must not be blank at launch",
            Field::EnvPolicy => {
                "replace | issei-wins | project-wins; empty = the env policy setting"
            }
            Field::Venv => {
                "a path (relative to dir) | off; empty = look for .venv / venv from dir up to the root"
            }
            Field::VenvActivate => {
                "true: run through the venv's bin/activate; false: only when it has no pyvenv.cfg"
            }
            Field::NativeDebug => {
                "auto | on | off: lldb on the Python process beside debugpy, for a Rust extension (auto: when one is found)"
            }
            _ => "",
        }
    }
}

/// What onboarding recorded for the project, in two lines (and a blank
/// one): its GitHub and gitops folder, then where its env comes from.
pub(crate) fn onboarding_lines(
    ws: &crate::tui::workspace::Workspace,
    p: &crate::model::Project,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(theme.muted);
    let o = p.id.and_then(|id| ws.db.onboarding(id).ok().flatten());
    let Some(o) = o else {
        return vec![
            Line::from(Span::styled(
                "  not onboarded: o on its row in the projects list asks for its GitHub and gitops folder",
                muted,
            )),
            Line::from(""),
        ];
    };
    let github = match &o.github {
        Some(g) => format!("{g} ({})", o.github_source.as_str()),
        None => "none".into(),
    };
    if o.library {
        return vec![
            Line::from(vec![
                Span::styled("  library", Style::default().fg(theme.accent)),
                Span::styled(
                    format!(" — nothing to run, no env · GitHub {github}"),
                    muted,
                ),
            ]),
            Line::from(""),
        ];
    }
    let pid = o.project_id;
    let envs = ws.db.project_envs(pid).unwrap_or_default();
    let secrets = {
        let mut keys: Vec<String> = ws
            .db
            .project_env_all(pid)
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v.secret)
            .map(|v| v.key)
            .collect();
        keys.sort();
        keys.dedup();
        keys.len()
    };
    let configs = ws.db.run_configs(pid).map(|c| c.len()).unwrap_or(0);
    let gitops = o
        .gitops_path
        .as_ref()
        .map(|g| g.display().to_string())
        .unwrap_or_else(|| "none".into());
    let env_line = if envs.is_empty() {
        "  env: its own values (Env tab), as before — no gitops environments".to_string()
    } else {
        let dev = crate::projenv::layout_for(&ws.cfg, &o).dev_env;
        let mut names: Vec<String> = Vec::new();
        if envs.iter().any(|e| e.name == dev) {
            names.push(crate::projenv::LOCAL.to_string());
        }
        names.extend(envs.iter().map(|e| e.name.clone()));
        let names: Vec<String> = crate::projenv::order_envs(&ws.cfg.gitops.env_order, names)
            .into_iter()
            .map(|n| {
                if n == crate::projenv::LOCAL {
                    format!("local ← {dev}")
                } else {
                    n
                }
            })
            .collect();
        format!(
            "  env from the store: {} · {secrets} secret(s) · {configs} run/debug config(s)",
            names.join(", ")
        )
    };
    vec![
        Line::from(Span::styled(
            format!("  GitHub {github} · gitops {gitops}"),
            muted,
        )),
        Line::from(Span::styled(env_line, muted)),
        Line::from(""),
    ]
}

pub struct ProjectView {
    ws: Shared,
    tx: UiSender<Msg>,
    field: usize,
}

impl ProjectView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self { ws, tx, field: 0 }
    }

    fn update_app(&mut self, f: impl FnOnce(&mut App) -> Result<(), String>) {
        let mut ws = self.ws.borrow_mut();
        let Some(mut app) = ws.app().cloned() else {
            return;
        };
        if let Err(e) = f(&mut app) {
            ws.error(e);
            return;
        }
        match ws.db.update_app(&app) {
            Ok(()) => {
                let _ = ws.reload();
                ws.notice(format!("saved {}", app.app_id));
                drop(ws);
                self.tx.app(Msg::Reload);
            }
            Err(e) => ws.error(e.to_string()),
        }
    }

    /// Enter on a field: flip the two-valued ones, prompt for the rest.
    fn edit(&mut self) -> KeyOutcome<Msg> {
        let fld = FIELDS[self.field];
        match fld {
            Field::Enabled => {
                self.update_app(|a| {
                    a.enabled = !a.enabled;
                    Ok(())
                });
                return KeyOutcome::Consumed;
            }
            Field::Role => {
                self.update_app(|a| {
                    a.role = match a.role {
                        AppRole::Service => AppRole::Task,
                        AppRole::Task => AppRole::Service,
                    };
                    Ok(())
                });
                return KeyOutcome::Consumed;
            }
            // auto → on → off → auto.
            Field::NativeDebug => {
                self.update_app(|a| {
                    a.native_debug = a.native_debug.next();
                    Ok(())
                });
                return KeyOutcome::Consumed;
            }
            _ => {}
        }
        let Some(app) = self.ws.borrow().app().cloned() else {
            return KeyOutcome::Consumed;
        };
        let i = self.field;
        let tx = self.tx.clone();
        KeyOutcome::Overlay(Box::new(
            Prompt::new(
                format!("{}: {}", app.app_id, fld.label()),
                fld.get(&app),
                tx,
                move |v| Some(Msg::Prompt(PromptId::AppField(i), v)),
            )
            .hint(fld.hint()),
        ))
    }
}

const FIELD_ROWS: &[Key] = &[
    k(
        "Enter, e",
        "edit",
        "edit the field (on / off and role flip, native debug cycles)",
    ),
    k("Space", "on/off", "turn the app on or off"),
    k(
        "r",
        "re-sync",
        "re-sync the app's keys from its sample file",
    ),
    k("h, Left, Esc", "back", "back to the project's page"),
];

/// An app's fields, on the projects page.
pub static FIELDS_KEYS: Table = Table {
    here: "projects › app fields",
    parts: &[FIELD_ROWS],
};

impl View<Msg> for ProjectView {
    fn keys(&self) -> &'static Table {
        &FIELDS_KEYS
    }

    fn title(&self) -> &str {
        "apps"
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(p) = ws.project() else {
            empty_hint(f, area, "no projects yet — press a to add one", theme);
            return;
        };
        let block = Block::bordered()
            .title(format!(" {} — {} ", p.slug, p.root.display()))
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let summary = onboarding_lines(&ws, p, theme);
        let Some(a) = ws.app() else {
            let mut lines = summary;
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  no apps in this project — r rescans it",
                Style::default().fg(theme.muted),
            )));
            f.render_widget(Paragraph::new(lines), inner);
            return;
        };
        let head = summary.len();
        let mut lines = summary;
        lines.extend([
            Line::from(vec![
                Span::styled(
                    format!("  {}", a.app_id),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "  {} {}  {}",
                        a.kind,
                        a.role,
                        if a.enabled { "on" } else { "off" }
                    ),
                    Style::default().fg(theme.muted),
                ),
            ]),
            Line::from(""),
        ]);
        for (i, fld) in FIELDS.iter().enumerate() {
            if i == APP_FIELDS {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  debugger  (the run tab's b debugs with these; w there writes launch.json)",
                    Style::default().fg(theme.muted),
                )));
            }
            let style = if i == self.field {
                Style::default().bg(theme.selection)
            } else {
                Style::default()
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{:>14}  ", fld.label()), style.fg(theme.muted)),
                Span::styled(format!("{:<40}", fld.get(a)), style),
                Span::styled(format!("  {}", fld.hint()), style.fg(theme.muted)),
            ]));
        }
        // The cursor's line: the two header lines, plus two for the group.
        let cursor_line = head + self.field + 2 + if self.field >= APP_FIELDS { 2 } else { 0 };
        let scroll = cursor_line.saturating_sub(inner.height.saturating_sub(1) as usize) as u16;
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if let Some(nv) = nav(&key) {
            return match nv {
                Nav::Left => KeyOutcome::Pass,
                Nav::Right => KeyOutcome::Consumed,
                nv => {
                    if let Some(i) = step(self.field, FIELDS.len(), nv) {
                        self.field = i;
                    }
                    KeyOutcome::Consumed
                }
            };
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char('e') => self.edit(),
            KeyCode::Char(' ') => {
                self.update_app(|a| {
                    a.enabled = !a.enabled;
                    Ok(())
                });
                KeyOutcome::Consumed
            }
            KeyCode::Char('r') => {
                let mut ws = self.ws.borrow_mut();
                let Some((root, app)) = ws.project().map(|p| p.root.clone()).zip(ws.app().cloned())
                else {
                    return KeyOutcome::Consumed;
                };
                let Some(sample) = &app.sample else {
                    ws.error(format!("{} has no sample", app.app_id));
                    return KeyOutcome::Consumed;
                };
                match std::fs::read_to_string(root.join(sample))
                    .map_err(|e| e.to_string())
                    .and_then(|t| {
                        crate::envops::resync(&ws.db, &app, &t).map_err(|e| e.to_string())
                    }) {
                    Ok(c) => ws.notice(format!(
                        "{}: re-synced from {}: {} added, {} refreshed",
                        app.app_id,
                        sample.display(),
                        c.added,
                        c.refreshed
                    )),
                    Err(e) => ws.error(e),
                }
                drop(ws);
                self.tx.app(Msg::Reload);
                KeyOutcome::Consumed
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Prompt(PromptId::AppField(i), Some(v)) => {
                let fld = FIELDS[*i];
                let v = v.clone();
                self.update_app(move |a| fld.set(a, &v));
                true
            }
            Msg::Reload => true,
            _ => false,
        }
    }
}
