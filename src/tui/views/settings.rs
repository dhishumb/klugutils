//! View 7: the settings table. `e` / Enter edits (booleans toggle);
//! every change is saved at once.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    config::Config,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::with_notice;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Text,
    Bool,
    Number,
    List,
}

pub(crate) struct Field {
    pub(crate) label: &'static str,
    pub(crate) kind: Kind,
    pub(crate) help: &'static str,
    pub(crate) get: fn(&Config) -> String,
    pub(crate) set: fn(&mut Config, &str) -> Result<(), String>,
}

fn num<T: std::str::FromStr>(v: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    v.trim().parse().map_err(|e| format!("{e}"))
}

pub(crate) fn bool_of(v: &str) -> bool {
    matches!(v.trim(), "true" | "yes" | "1" | "on")
}

pub(crate) const FIELDS: &[Field] = &[
    Field {
        label: "editor command",
        kind: Kind::Text,
        help: "e.g. code, nvim, kludge, cursor",
        get: |c| c.editor.command.clone(),
        set: |c, v| {
            c.editor.command = v.trim().to_string();
            Ok(())
        },
    },
    Field {
        label: "editor args",
        kind: Kind::Text,
        help: "{files} = the env file(s), {root} = project root; GUI editors need --wait",
        get: |c| crate::model::shell_join(&c.editor.args),
        set: |c, v| {
            c.editor.args = crate::model::shell_split(v);
            Ok(())
        },
    },
    Field {
        label: "open editor on debug",
        kind: Kind::Bool,
        help: "after a debug launch, open the editor on the project root",
        get: |c| c.editor.open_on_debug.to_string(),
        set: |c, v| {
            c.editor.open_on_debug = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "editor is a terminal app",
        kind: Kind::Bool,
        help: "true: issei suspends to open it on debug; false: it is spawned detached",
        get: |c| c.editor.terminal.to_string(),
        set: |c, v| {
            c.editor.terminal = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "node debug port base",
        kind: Kind::Number,
        help: "first --inspect port tried",
        get: |c| c.ports.node_debug_base.to_string(),
        set: |c, v| {
            c.ports.node_debug_base = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "python debug port base",
        kind: Kind::Number,
        help: "first debugpy port tried",
        get: |c| c.ports.python_debug_base.to_string(),
        set: |c, v| {
            c.ports.python_debug_base = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "debug port span",
        kind: Kind::Number,
        help: "how many ports above each base are tried",
        get: |c| c.ports.debug_span.to_string(),
        set: |c, v| {
            c.ports.debug_span = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "ready timeout (s)",
        kind: Kind::Number,
        help: "a service must open its port within this",
        get: |c| c.timeouts.ready_secs.to_string(),
        set: |c, v| {
            c.timeouts.ready_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "task timeout (s)",
        kind: Kind::Number,
        help: "a task must exit within this; 0 = no limit",
        get: |c| c.timeouts.task_secs.to_string(),
        set: |c, v| {
            c.timeouts.task_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "build timeout (s)",
        kind: Kind::Number,
        help: "a debug pre-step (cargo build) must finish within this",
        get: |c| c.timeouts.build_secs.to_string(),
        set: |c, v| {
            c.timeouts.build_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "stop grace (s)",
        kind: Kind::Number,
        help: "SIGTERM → SIGKILL",
        get: |c| c.timeouts.term_grace_secs.to_string(),
        set: |c, v| {
            c.timeouts.term_grace_secs = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "probe interval (ms)",
        kind: Kind::Number,
        help: "how often a service port is tried",
        get: |c| c.timeouts.probe_interval_ms.to_string(),
        set: |c, v| {
            c.timeouts.probe_interval_ms = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "sample file names",
        kind: Kind::List,
        help: "tried in order in each app dir, then up to the root",
        get: |c| c.sample_names.join(" "),
        set: |c, v| {
            c.sample_names = v.split_whitespace().map(String::from).collect();
            Ok(())
        },
    },
    Field {
        label: "log lines per app",
        kind: Kind::Number,
        help: "output kept per running app",
        get: |c| c.log_lines_per_app.to_string(),
        set: |c, v| {
            c.log_lines_per_app = num(v)?;
            Ok(())
        },
    },
    Field {
        label: "mask secrets",
        kind: Kind::Bool,
        help: "hide values of secret-looking keys in the grid (* reveals)",
        get: |c| c.mask_secrets.to_string(),
        set: |c, v| {
            c.mask_secrets = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "rust launch fallback",
        kind: Kind::Bool,
        help: "also write an lldb `launch` config (it carries env values) for when attach is refused",
        get: |c| c.rust_launch_fallback.to_string(),
        set: |c, v| {
            c.rust_launch_fallback = bool_of(v);
            Ok(())
        },
    },
    Field {
        label: "browser start dir",
        kind: Kind::Text,
        help: "where `a` (add project) opens; empty = where issei was started. Remembered on close",
        get: |c| c.browse_dir.clone(),
        set: |c, v| {
            c.browse_dir = v.trim().to_string();
            Ok(())
        },
    },
];

/// The index of the setting labelled `label` (the Debug tab edits a
/// few of them in place).
pub(crate) fn field_index(label: &str) -> usize {
    FIELDS
        .iter()
        .position(|f| f.label == label)
        .unwrap_or_else(|| panic!("no setting labelled {label}"))
}

pub struct SettingsView {
    ws: Shared,
    tx: UiSender<Msg>,
    cursor: usize,
}

impl SettingsView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self { ws, tx, cursor: 0 }
    }

    fn apply(&mut self, i: usize, v: &str) {
        let mut ws = self.ws.borrow_mut();
        let mut cfg = ws.cfg.clone();
        if let Err(e) = (FIELDS[i].set)(&mut cfg, v) {
            ws.error(format!("{}: {e}", FIELDS[i].label));
            return;
        }
        match cfg.save(&ws.db) {
            Ok(()) => {
                ws.cfg = cfg;
                ws.notice(format!("saved {}", FIELDS[i].label));
            }
            Err(e) => ws.error(e.to_string()),
        }
    }
}

impl View<Msg> for SettingsView {
    fn title(&self) -> &str {
        "settings"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![("j/k", "move"), ("e/Enter", "edit / toggle")]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let block = Block::bordered()
            .title(format!(
                " settings — {} ",
                ws.db.root().join("issei.db").display()
            ))
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let lines: Vec<Line> = FIELDS
            .iter()
            .enumerate()
            .map(|(i, fld)| {
                let sel = i == self.cursor;
                let style = if sel {
                    Style::default().bg(theme.selection)
                } else {
                    Style::default()
                };
                Line::from(vec![
                    Span::styled(format!("{:>26}  ", fld.label), style.fg(theme.muted)),
                    Span::styled(
                        format!("{:<24}", (fld.get)(&ws.cfg)),
                        style.add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  {}", fld.help), style.fg(theme.muted)),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.cursor = (self.cursor + 1).min(FIELDS.len() - 1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                KeyOutcome::Consumed
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                let fld = &FIELDS[self.cursor];
                let current = (fld.get)(&self.ws.borrow().cfg);
                if matches!(fld.kind, Kind::Bool) {
                    let next = (!bool_of(&current)).to_string();
                    self.apply(self.cursor, &next);
                    return KeyOutcome::Consumed;
                }
                let i = self.cursor;
                let tx = self.tx.clone();
                KeyOutcome::Overlay(Box::new(
                    Prompt::new(fld.label, current, tx, move |v| {
                        Some(Msg::Prompt(PromptId::Setting(i), v))
                    })
                    .hint(fld.help),
                ))
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Prompt(PromptId::Setting(i), Some(v)) => {
                self.apply(*i, v);
                true
            }
            _ => false,
        }
    }
}
