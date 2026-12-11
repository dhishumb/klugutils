//! The profile picker (`<leader> p`, the palette's "Set app profile..." /
//! "Set HTTP profile..."): a small list of every profile, `@` on this
//! session's app profile, `Enter` picks, `Esc` cancels.
//!
//! Per session, like every overlay (`App::profile_picker`). The names are
//! read from the [`EnvStore`] on a `kludge-profile-list` thread - never on
//! the session thread - and merged in [`ProfilePicker::poll`]; until then
//! the list says `loading...`. What a pick *does* is the shell's: the app
//! profile goes through `App::set_profile` (`TabAction::SetProfile`'s
//! path), a pin goes to the active tab's `Tab::pin_profile`.

use std::sync::mpsc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_storage::{EnvStore, KvHandle};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

/// What the pick is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickFor {
    /// This session's app profile (`profile:<name>` on the status row).
    App,
    /// The active tab's own profile (`Tab::pin_profile`), named by its
    /// `Tab::profile_pin_label` (`"HTTP"`).
    Pin(&'static str),
}

/// What a key did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickOutcome {
    /// Handled; stay open.
    Consumed,
    /// Close without picking.
    Close,
    /// Close and use this profile.
    Pick(String),
}

type ListRead = Result<Vec<String>, String>;

/// The picker's state.
pub struct ProfilePicker {
    pub purpose: PickFor,
    /// `None` while the names are being read.
    pub names: Option<Vec<String>>,
    pub error: Option<String>,
    pub cursor: usize,
    /// This session's app profile (`@`).
    pub current: String,
    rx: Option<mpsc::Receiver<ListRead>>,
}

impl ProfilePicker {
    /// Open over `kv`: the names are read on a thread (see [`Self::poll`]).
    pub fn open(kv: KvHandle, purpose: PickFor, current: &str) -> Self {
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("kludge-profile-list".into())
            .spawn(move || {
                let _ = tx.send(EnvStore::new(kv).list());
            });
        let mut p = Self {
            purpose,
            names: None,
            error: None,
            cursor: 0,
            current: current.to_string(),
            rx: None,
        };
        match started {
            Ok(_) => p.rx = Some(rx),
            Err(e) => p.error = Some(format!("profiles: {e}")),
        }
        p
    }

    /// A picker over `names` already read (tests).
    #[cfg(test)]
    pub fn with_names(purpose: PickFor, current: &str, names: Vec<String>) -> Self {
        let mut p = Self {
            purpose,
            names: None,
            error: None,
            cursor: 0,
            current: current.to_string(),
            rx: None,
        };
        p.adopt(names);
        p
    }

    fn adopt(&mut self, names: Vec<String>) {
        self.cursor = names.iter().position(|n| *n == self.current).unwrap_or(0);
        self.names = Some(names);
    }

    /// Merge the read once it is in. Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(Ok(names)) => {
                self.rx = None;
                self.adopt(names);
                true
            }
            Ok(Err(e)) => {
                self.rx = None;
                self.error = Some(e);
                self.names = Some(Vec::new());
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                self.names = Some(Vec::new());
                true
            }
        }
    }

    /// Still reading the names.
    pub fn loading(&self) -> bool {
        self.rx.is_some()
    }

    /// The whole key handling. Pure.
    pub fn handle_key(&mut self, key: KeyEvent) -> PickOutcome {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return PickOutcome::Consumed;
        }
        let n = self.names.as_ref().map_or(0, Vec::len);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => PickOutcome::Close,
            KeyCode::Down | KeyCode::Char('j') if n > 0 => {
                self.cursor = (self.cursor + 1) % n;
                PickOutcome::Consumed
            }
            KeyCode::Up | KeyCode::Char('k') if n > 0 => {
                self.cursor = (self.cursor + n - 1) % n;
                PickOutcome::Consumed
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.cursor = 0;
                PickOutcome::Consumed
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.cursor = n.saturating_sub(1);
                PickOutcome::Consumed
            }
            KeyCode::Enter => match self.names.as_ref().and_then(|v| v.get(self.cursor)) {
                Some(name) => PickOutcome::Pick(name.clone()),
                None => PickOutcome::Consumed,
            },
            _ => PickOutcome::Consumed,
        }
    }

    /// The title: what Enter sets.
    pub fn title(&self) -> String {
        match self.purpose {
            PickFor::App => " app profile ".into(),
            PickFor::Pin(label) => format!(" {} profile ", label.to_ascii_lowercase()),
        }
    }

    /// The body rows as text (`@` = the app profile), for the render and
    /// the tests.
    pub fn rows(&self) -> Vec<String> {
        match &self.names {
            None => vec!["  loading...".into()],
            Some(v) if v.is_empty() => vec![match &self.error {
                Some(e) => format!("  {e}"),
                None => "  (no profiles)".into(),
            }],
            Some(v) => v
                .iter()
                .map(|n| {
                    let mark = if *n == self.current { '@' } else { ' ' };
                    format!("{mark} {n}")
                })
                .collect(),
        }
    }

    /// The footer: one line at most `width` wide from the picker's table
    /// (`global_help::PROFILE_PICKER`), `? keys` last.
    pub fn footer(&self, width: usize) -> String {
        crate::global_help::overlay_footer(&crate::global_help::PROFILE_PICKER, width)
    }

    /// Draw centred over `area`, cleared through `overlay::clear`.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let rows = self.rows();
        let longest = rows
            .iter()
            .map(|r| r.chars().count())
            .chain([
                crate::global_help::overlay_footer_room(&crate::global_help::PROFILE_PICKER, 60),
                self.title().len(),
            ])
            .max()
            .unwrap_or(10);
        let w = (longest as u16 + 4).max(28).min(area.width);
        let body = (rows.len() as u16).min(area.height.saturating_sub(4).max(1));
        let h = (body + 3).min(area.height);
        let rect = Rect {
            x: area.x + area.width.saturating_sub(w) / 2,
            y: area.y + area.height.saturating_sub(h) / 2,
            width: w,
            height: h,
        };
        kludge_tab_api::overlay::clear(frame, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                self.title(),
                Style::default()
                    .fg(Color::LightYellow)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(Color::LightYellow));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let visible = inner.height.saturating_sub(1) as usize;
        let top = self.cursor.saturating_sub(visible.saturating_sub(1));
        let mut lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(top)
            .take(visible)
            .map(|(i, r)| {
                let st = if self.names.as_ref().is_some_and(|v| !v.is_empty()) && i == self.cursor {
                    Style::default().fg(Color::Black).bg(Color::LightYellow)
                } else {
                    Style::default()
                };
                Line::styled(r.clone(), st)
            })
            .collect();
        while lines.len() < visible {
            lines.push(Line::raw(""));
        }
        lines.push(Line::styled(
            self.footer(inner.width as usize),
            Style::default().fg(Color::DarkGray),
        ));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn names() -> Vec<String> {
        ["local", "dev", "qa"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn opens_on_the_current_profile_and_picks_with_enter() {
        let mut p = ProfilePicker::with_names(PickFor::App, "dev", names());
        assert_eq!(p.cursor, 1);
        assert_eq!(p.rows(), ["  local", "@ dev", "  qa"]);
        assert_eq!(p.handle_key(key(KeyCode::Char('j'))), PickOutcome::Consumed);
        assert_eq!(
            p.handle_key(key(KeyCode::Enter)),
            PickOutcome::Pick("qa".into())
        );
        assert_eq!(p.handle_key(key(KeyCode::Down)), PickOutcome::Consumed);
        assert_eq!(p.cursor, 0, "wraps");
        assert_eq!(p.handle_key(key(KeyCode::Esc)), PickOutcome::Close);
        assert_eq!(p.title(), " app profile ");
        let pin = ProfilePicker::with_names(PickFor::Pin("HTTP"), "dev", names());
        assert_eq!(pin.title(), " http profile ");
        // The footer is the table's, one line at any width, `? keys` last.
        assert_eq!(
            pin.footer(60),
            "Enter use it  Esc / q cancel  ... 1/3  ? keys"
        );
        for w in [20, 40, 60, 80, 200] {
            let f = pin.footer(w);
            assert!(
                f.chars().count() <= w && f.ends_with("? keys"),
                "{w}: {f:?}"
            );
        }
    }

    #[test]
    fn loading_and_empty_lists_pick_nothing() {
        let mut p = ProfilePicker::with_names(PickFor::App, "x", Vec::new());
        assert_eq!(p.rows(), ["  (no profiles)"]);
        assert_eq!(p.handle_key(key(KeyCode::Enter)), PickOutcome::Consumed);
        assert_eq!(p.handle_key(key(KeyCode::Char('j'))), PickOutcome::Consumed);
        p.names = None;
        assert_eq!(p.rows(), ["  loading..."]);
    }
}
