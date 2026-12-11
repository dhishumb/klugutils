//! The session switcher (`<leader> <leader> <leader>`, the palette's
//! "Switch session...", keymap `session.switch`): the server's sessions -
//! id, the tab in front, cwd, attached / detached, age - with `Enter`
//! moving THIS client to the selected one (`ClientMsg::Switch`: the old
//! session keeps running detached), `n` a new session in this session's
//! cwd, `d` ending a detached one (after `y`), `Esc` closing.
//!
//! Per session (`App::session_switch`), like every overlay. The list comes
//! from the session's [`crate::frontend::Frontend::sessions`] (the
//! server's registry - no I/O) when it opens and after every action;
//! what a key asks for comes back as a [`SwitchOutcome`] and the shell
//! hands it to the frontend between events (`App::run`), since only the
//! frontend can reach the server. Standalone has no server: the list is
//! this one session, and `Enter` / `n` / `d` say they need the daemon.

use crossterm::event::{KeyCode, KeyEvent};
use kludge_ipc::{SessionId, SessionInfo};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::frontend::SessionOp;

/// What a key did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchOutcome {
    /// Handled; stay open.
    Consumed,
    /// Close.
    Close,
    /// Ask the server for this (the shell passes it to the frontend).
    Op(SessionOp),
}

/// The switcher's state.
pub struct SessionSwitcher {
    /// The sessions, by id; `None` until the first list arrives.
    pub sessions: Option<Vec<SessionInfo>>,
    /// This session's id (`None` standalone).
    pub this: Option<SessionId>,
    pub cursor: usize,
    /// `d` asked: the next key answers (`y` ends the session).
    pub confirm_end: Option<SessionId>,
    /// The last action's result or a refusal.
    pub note: Option<(String, bool)>,
    /// Standalone: no server to ask.
    pub standalone: bool,
    /// The list is stale (an action ran): the shell re-reads it.
    pub wants_list: bool,
}

impl SessionSwitcher {
    /// Open; the shell fills the list from its frontend (`set_list`).
    pub fn open() -> Self {
        Self {
            sessions: None,
            this: None,
            cursor: 0,
            confirm_end: None,
            note: None,
            standalone: false,
            wants_list: true,
        }
    }

    /// The server's list (`None`: standalone, so `standalone_row` is the
    /// only row). The cursor opens on this session, and stays on the
    /// same id across a refresh when it can.
    pub fn set_list(
        &mut self,
        list: Option<Vec<SessionInfo>>,
        this: Option<SessionId>,
        standalone_row: impl FnOnce() -> SessionInfo,
    ) {
        let keep = self.selected().map(|s| s.id);
        self.standalone = list.is_none();
        let mut list = list.unwrap_or_else(|| vec![standalone_row()]);
        list.sort_by_key(|s| s.id);
        self.this = this.or(self.standalone.then(|| list[0].id));
        let first = self.sessions.is_none();
        self.sessions = Some(list);
        let target = if first { self.this } else { keep };
        self.cursor = target
            .and_then(|id| self.rows().iter().position(|s| s.id == id))
            .unwrap_or(0)
            .min(self.rows().len().saturating_sub(1));
        self.wants_list = false;
    }

    fn rows(&self) -> &[SessionInfo] {
        self.sessions.as_deref().unwrap_or(&[])
    }

    /// The session under the cursor.
    pub fn selected(&self) -> Option<&SessionInfo> {
        self.rows().get(self.cursor)
    }

    /// Show `msg` (an error when `!ok`).
    pub fn set_note(&mut self, msg: String, ok: bool) {
        self.note = Some((msg, ok));
    }

    /// One key. `cwd` / `shell` are this session's, for `n`.
    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        cwd: &std::path::Path,
        shell: &str,
    ) -> SwitchOutcome {
        if let Some(id) = self.confirm_end.take() {
            if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                self.wants_list = true;
                return SwitchOutcome::Op(SessionOp::End(id));
            }
            self.set_note("kept".into(), true);
            return SwitchOutcome::Consumed;
        }
        let n = self.rows().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return SwitchOutcome::Close,
            KeyCode::Char('j') | KeyCode::Down if n > 0 => self.cursor = (self.cursor + 1) % n,
            KeyCode::Char('k') | KeyCode::Up if n > 0 => self.cursor = (self.cursor + n - 1) % n,
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = n.saturating_sub(1),
            KeyCode::Char('R') => self.wants_list = true,
            KeyCode::Enter => {
                let Some(s) = self.selected().cloned() else {
                    return SwitchOutcome::Consumed;
                };
                if Some(s.id) == self.this {
                    return SwitchOutcome::Close;
                }
                if s.attached {
                    self.set_note(format!("session {} has a client of its own", s.id), false);
                    return SwitchOutcome::Consumed;
                }
                return SwitchOutcome::Op(SessionOp::Switch(s.id));
            }
            KeyCode::Char('n') => {
                self.wants_list = true;
                return SwitchOutcome::Op(SessionOp::New {
                    cwd: cwd.to_path_buf(),
                    shell: shell.to_string(),
                });
            }
            KeyCode::Char('d') => {
                let Some(s) = self.selected().cloned() else {
                    return SwitchOutcome::Consumed;
                };
                if Some(s.id) == self.this {
                    self.set_note("this session: q ends it".into(), false);
                } else if s.attached {
                    self.set_note(
                        format!(
                            "session {} has a client: only a detached one ends here",
                            s.id
                        ),
                        false,
                    );
                } else if self.standalone {
                    self.set_note(crate::frontend::NEEDS_DAEMON.into(), false);
                } else {
                    self.confirm_end = Some(s.id);
                }
            }
            _ => {}
        }
        SwitchOutcome::Consumed
    }

    /// The table's rows: `> 3  attached  this  Editor  ~/src/x  12m`.
    pub fn lines(&self) -> Vec<String> {
        let Some(rows) = self.sessions.as_ref() else {
            return vec!["  loading...".into()];
        };
        let tab_w = rows
            .iter()
            .map(|s| s.active_tab.len())
            .max()
            .unwrap_or(3)
            .max(3);
        rows.iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "{} {:<4} {:<8} {:<4}  {:<tab_w$}  {:>6}  {}",
                    if i == self.cursor { ">" } else { " " },
                    s.id,
                    if s.attached { "attached" } else { "detached" },
                    if Some(s.id) == self.this { "this" } else { "" },
                    s.active_tab,
                    format_age(s.age_secs),
                    short_path(&s.cwd),
                )
            })
            .collect()
    }

    /// The bottom line, at most `width` wide: the confirm, or the keys -
    /// one line from the switcher's table (`global_help::SWITCHER`),
    /// `? keys` last.
    pub fn footer(&self, width: usize) -> String {
        if let Some(id) = self.confirm_end {
            return format!("end session {id} for good? y ends it, any other key keeps it");
        }
        crate::global_help::overlay_footer(&crate::global_help::SWITCHER, width)
    }

    /// Draw centred over `area`.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let lines = self.lines();
        let footer = self.footer(crate::global_help::overlay_footer_room(
            &crate::global_help::SWITCHER,
            64,
        ));
        let note = self
            .note
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        let longest = lines
            .iter()
            .map(|r| r.chars().count())
            .chain([footer.len(), note.len(), 24])
            .max()
            .unwrap_or(24);
        let w = (longest as u16 + 4).min(area.width);
        let body = (lines.len() as u16).min(area.height.saturating_sub(6).max(1));
        let h = (body + 5).min(area.height);
        let rect = Rect {
            x: area.x + area.width.saturating_sub(w) / 2,
            y: area.y + area.height.saturating_sub(h) / 2,
            width: w,
            height: h,
        };
        kludge_tab_api::overlay::clear(frame, rect);
        let title = if self.standalone {
            " sessions (standalone: no server) "
        } else {
            " sessions "
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                title,
                Style::default()
                    .fg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(Color::LightCyan));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let visible = inner.height.saturating_sub(3) as usize;
        let top = self.cursor.saturating_sub(visible.saturating_sub(1));
        let mut out: Vec<Line> = vec![Line::styled(
            format!(
                "  {:<4} {:<8} {:<4}  tab / age / directory",
                "id", "state", ""
            ),
            Style::default().fg(Color::DarkGray),
        )];
        out.extend(
            lines
                .iter()
                .enumerate()
                .skip(top)
                .take(visible)
                .map(|(i, r)| {
                    let st = if self.sessions.is_some() && i == self.cursor {
                        Style::default().fg(Color::Black).bg(Color::LightCyan)
                    } else {
                        Style::default()
                    };
                    Line::styled(r.clone(), st)
                }),
        );
        while out.len() < visible + 1 {
            out.push(Line::raw(""));
        }
        out.push(match &self.note {
            Some((m, true)) => Line::styled(m.clone(), Style::default().fg(Color::LightGreen)),
            Some((m, false)) => Line::styled(m.clone(), Style::default().fg(Color::LightRed)),
            None => Line::raw(""),
        });
        out.push(Line::styled(
            self.footer(inner.width as usize),
            Style::default().fg(Color::DarkGray),
        ));
        frame.render_widget(Paragraph::new(out), inner);
    }
}

/// `42s` / `7m` / `3h12m` / `2d4h`.
pub fn format_age(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
        _ => format!("{}d{}h", secs / 86_400, (secs % 86_400) / 3600),
    }
}

/// `~/src/x` for a path under `$HOME`, cut to its last 40 chars (ASCII
/// `...`).
fn short_path(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    let s = match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    };
    let n = s.chars().count();
    if n > 40 {
        format!("...{}", s.chars().skip(n - 37).collect::<String>())
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use std::path::PathBuf;

    fn info(id: u32, attached: bool) -> SessionInfo {
        SessionInfo {
            id,
            cwd: PathBuf::from(format!("/w/{id}")),
            active_tab: "Editor".into(),
            attached,
            age_secs: 65,
            buffers: 0,
            built_tabs: vec![],
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn sw(list: Vec<SessionInfo>, this: u32) -> SessionSwitcher {
        let mut s = SessionSwitcher::open();
        s.set_list(Some(list), Some(this), || unreachable!());
        s
    }

    #[test]
    fn opens_on_this_session_and_enter_switches_to_a_detached_one() {
        let mut s = sw(vec![info(3, false), info(1, true), info(2, false)], 1);
        assert_eq!(s.selected().unwrap().id, 1, "opens on this session, sorted");
        let p = std::path::Path::new("/here");
        assert_eq!(
            s.handle_key(key(KeyCode::Enter), p, "sh"),
            SwitchOutcome::Close,
            "this one: close"
        );
        s.handle_key(key(KeyCode::Char('j')), p, "sh");
        assert_eq!(
            s.handle_key(key(KeyCode::Enter), p, "sh"),
            SwitchOutcome::Op(SessionOp::Switch(2))
        );
        assert_eq!(
            s.handle_key(key(KeyCode::Char('n')), p, "zsh"),
            SwitchOutcome::Op(SessionOp::New {
                cwd: "/here".into(),
                shell: "zsh".into()
            })
        );
        let lines = s.lines();
        assert!(
            lines[0].contains("attached") && lines[0].contains("this"),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("> 2") && lines[1].contains("detached") && lines[1].contains("1m"),
            "{lines:?}"
        );
    }

    #[test]
    fn d_ends_only_a_detached_session_after_y() {
        let p = std::path::Path::new("/");
        let mut s = sw(vec![info(1, true), info(2, false), info(3, true)], 1);
        s.handle_key(key(KeyCode::Char('d')), p, "sh");
        assert!(s.note.as_ref().unwrap().0.contains("q ends it"));
        s.handle_key(key(KeyCode::Char('G')), p, "sh");
        s.handle_key(key(KeyCode::Char('d')), p, "sh");
        assert!(s.note.as_ref().unwrap().0.contains("has a client"));
        s.handle_key(key(KeyCode::Char('k')), p, "sh");
        assert_eq!(
            s.handle_key(key(KeyCode::Char('d')), p, "sh"),
            SwitchOutcome::Consumed
        );
        assert!(s.footer(80).contains("end session 2"));
        assert_eq!(
            s.handle_key(key(KeyCode::Char('n')), p, "sh"),
            SwitchOutcome::Consumed,
            "kept"
        );
        s.handle_key(key(KeyCode::Char('d')), p, "sh");
        assert_eq!(
            s.handle_key(key(KeyCode::Char('y')), p, "sh"),
            SwitchOutcome::Op(SessionOp::End(2))
        );
        assert!(s.wants_list);
    }

    /// The keys line is the table's, one line at every width with `?
    /// keys` last, and holds no key the table does not have.
    #[test]
    fn the_footer_is_one_line_from_the_table() {
        let s = sw(vec![info(1, true)], 1);
        for w in [24, 40, 60, 80, 120, 200] {
            let f = s.footer(w);
            assert!(f.chars().count() <= w, "{w}: {f:?}");
            assert!(f.ends_with("? keys"), "{w}: {f:?}");
            let mut rest = format!("  {f}  ");
            let mut rows: Vec<String> = crate::global_help::SWITCHER
                .keys
                .iter()
                .map(|(k, s, _)| format!("  {k} {s}  "))
                .collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.len()));
            for r in rows {
                while rest.contains(&r) {
                    rest = rest.replacen(&r, "    ", 1);
                }
            }
            let stray: Vec<&str> = rest
                .split_whitespace()
                .filter(|t| !matches!(*t, "?" | "keys" | "...") && !t.contains('/'))
                .collect();
            assert!(stray.is_empty(), "{w}: {f:?} has {stray:?}");
        }
        assert!(s.footer(200).starts_with("Enter switch  Esc / q close"));
    }

    #[test]
    fn standalone_shows_one_row() {
        let mut s = SessionSwitcher::open();
        s.set_list(None, None, || info(1, true));
        assert!(s.standalone);
        assert_eq!(s.lines().len(), 1);
        assert_eq!(s.this, Some(1));
    }

    #[test]
    fn ages_are_short() {
        assert_eq!(format_age(5), "5s");
        assert_eq!(format_age(600), "10m");
        assert_eq!(format_age(3 * 3600 + 120), "3h02m");
        assert_eq!(format_age(2 * 86_400 + 4 * 3600), "2d4h");
    }
}
