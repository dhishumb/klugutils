//! Cross-app command palette (F4).
//!
//! Single overlay listing every globally-addressable action so users
//! can launch things without remembering tab-specific chords. Three
//! categories:
//!
//! * **App** — open help, focus chat, cycle chat / terminal, quit,
//!   the palette itself, …  Routed through the existing
//!   [`crate::keymaps::Action`] enum so changes there flow into the
//!   palette automatically.
//! * **Tab** — jump to top-level tab N. Built dynamically from the
//!   loaded tab list (so addon tabs disabled at compile time just
//!   don't appear).
//! * **Chat** — every `!cmd` chat slash-command. The catalog lives on
//!   [`crate::chat::ChatPane`] so chat.rs is the single source of
//!   truth; the palette pre-fills `!cmd ` into the chat input and
//!   focuses chat, letting the user complete arguments before pressing
//!   Enter (no-arg commands just need one more Enter to run).
//!
//! Fuzzy matcher is intentionally simple: case-insensitive substring
//! against `label` first, then against `hint`. Earlier matches score
//! higher. No external crate (`nucleo-matcher`, `fuzzy-matcher`, …)
//! — overkill for ~30 entries.

use crate::keymaps::Action;

/// One palette entry. `kind` is the side-effect to perform when the
/// user picks the row.
#[derive(Clone, Debug)]
pub struct PaletteEntry {
    pub label: String,
    pub hint: String,
    pub kind: PaletteKind,
}

/// What invoking a palette entry does.
#[derive(Clone, Debug)]
pub enum PaletteKind {
    /// Dispatch via the existing keymap-action machinery in `App`.
    App(Action),
    /// Switch to top-level tab `idx` (zero-based).
    Tab(usize),
    /// Pre-fill `!<command> ` into the chat input and focus chat.
    /// User completes arguments and presses Enter to run (or just
    /// Enter for a no-arg command).
    Chat(&'static str),
    /// Open the profile picker to pin the active tab's own profile (the
    /// HTTP tab's `{{KEY}}` one), labelled by `Tab::profile_pin_label`.
    PinProfile,
}

/// Live overlay state. `None` on `App` when the palette is closed.
pub struct PaletteState {
    pub query: String,
    pub entries: Vec<PaletteEntry>,
    pub filtered: Vec<usize>,
    pub cursor: usize,
    /// Set once `session.end` was picked: the palette is asking "are you
    /// sure?" and the next key answers it.
    pub confirm_end: bool,
}

/// The prompt the palette shows while `confirm_end` is set.
pub const CONFIRM_END_PROMPT: &str =
    "end this session for good? Enter / y to confirm, Esc / n to go back";

/// What a key does while the palette is confirming `session.end`.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfirmOutcome {
    /// End the session.
    Confirmed,
    /// Back to the list.
    Cancelled,
    /// Not an answer; keep asking.
    Pending,
}

impl PaletteState {
    pub fn new(entries: Vec<PaletteEntry>) -> Self {
        let filtered: Vec<usize> = (0..entries.len()).collect();
        Self {
            query: String::new(),
            entries,
            filtered,
            cursor: 0,
            confirm_end: false,
        }
    }

    /// Answer the `session.end` confirmation with `code`. Pure, so the
    /// two-step flow is unit-tested rather than driven through a pty.
    pub fn confirm_key(&mut self, code: crossterm::event::KeyCode) -> ConfirmOutcome {
        use crossterm::event::KeyCode;
        match code {
            KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => ConfirmOutcome::Confirmed,
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.confirm_end = false;
                ConfirmOutcome::Cancelled
            }
            _ => ConfirmOutcome::Pending,
        }
    }

    pub fn update_filter(&mut self) {
        let needle = self.query.to_lowercase();
        if needle.is_empty() {
            self.filtered = (0..self.entries.len()).collect();
            self.cursor = 0;
            return;
        }
        let mut scored: Vec<(usize, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| score(&needle, &e.label, &e.hint).map(|s| (i, s)))
            .collect();
        // Lower score = better match. Stable sort preserves insertion
        // order (App → Tab → Chat) for ties.
        scored.sort_by_key(|&(_, s)| s);
        self.filtered = scored.into_iter().map(|(i, _)| i).collect();
        self.cursor = 0;
    }

    pub fn selected(&self) -> Option<&PaletteEntry> {
        self.filtered
            .get(self.cursor)
            .and_then(|&i| self.entries.get(i))
    }

    pub fn move_cursor(&mut self, delta: i32) {
        if self.filtered.is_empty() {
            return;
        }
        let n = self.filtered.len() as i32;
        let next = (self.cursor as i32 + delta).rem_euclid(n);
        self.cursor = next as usize;
    }

    pub fn jump_first(&mut self) {
        self.cursor = 0;
    }

    pub fn jump_last(&mut self) {
        if !self.filtered.is_empty() {
            self.cursor = self.filtered.len() - 1;
        }
    }
}

/// Score a (label, hint) pair against `needle`. Lower is better.
/// `None` if neither matches.
fn score(needle: &str, label: &str, hint: &str) -> Option<usize> {
    let l = label.to_lowercase();
    if let Some(pos) = l.find(needle) {
        // Label match: position + 0 (prefer label hits over hint
        // hits unconditionally by keeping label scores in 0..1000
        // and adding a large constant for hint-only hits).
        return Some(pos);
    }
    let h = hint.to_lowercase();
    if let Some(pos) = h.find(needle) {
        return Some(1000 + pos);
    }
    None
}

/// Build the full entry list for a constructed app. `tab_names` is in
/// the same order as `App.tabs`, so the index matches.
/// `chat_commands` is whatever [`crate::chat::ChatPane::commands`]
/// returns.
pub fn build_entries(
    tab_names: &[&str],
    chat_commands: Vec<(&'static str, &'static str)>,
) -> Vec<PaletteEntry> {
    let mut out: Vec<PaletteEntry> = Vec::new();

    // App actions — anything the user can also bind in keymaps.toml.
    out.extend([
        PaletteEntry {
            label: "Help - show keybindings overlay".into(),
            hint: "? | F1 | <leader> ?".into(),
            kind: PaletteKind::App(Action::Help),
        },
        PaletteEntry {
            label: "Process / system popup".into(),
            hint: "CPU + memory + process list (~)".into(),
            kind: PaletteKind::App(Action::Process),
        },
        PaletteEntry {
            label: "Focus chat input".into(),
            hint: "type your prompt or !command".into(),
            kind: PaletteKind::App(Action::ChatFocus),
        },
        PaletteEntry {
            label: "Cycle chat pane size".into(),
            hint: "Collapsed -> Normal -> Maximized".into(),
            kind: PaletteKind::App(Action::ChatCycle),
        },
        PaletteEntry {
            label: "Cycle inline terminal".into(),
            hint: "show it and give it the keys; Esc hides it, its shell kept | <leader> s".into(),
            kind: PaletteKind::App(Action::TerminalCycle),
        },
        PaletteEntry {
            label: "Suspend to shell".into(),
            hint: "exit shell (`exit` or ^D) to return".into(),
            kind: PaletteKind::App(Action::ShellSuspend),
        },
        PaletteEntry {
            label: "Tab - next".into(),
            hint: "Tab (Esc first from an input-capturing tab)".into(),
            kind: PaletteKind::App(Action::TabNext),
        },
        PaletteEntry {
            label: "Tab - previous".into(),
            hint: "Shift+Tab".into(),
            kind: PaletteKind::App(Action::TabPrev),
        },
        PaletteEntry {
            label: "Search workspace - files | text | vector | rag | ask".into(),
            hint: "<leader> f | <leader> / | F3".into(),
            kind: PaletteKind::App(Action::Search),
        },
        PaletteEntry {
            label: "Set app profile...".into(),
            hint: "pick this session's profile | <leader> p".into(),
            kind: PaletteKind::App(Action::ProfilePick),
        },
        PaletteEntry {
            label: "keys - pin the which-key sheet".into(),
            hint: "chord sheet for the current level (Esc closes)".into(),
            kind: PaletteKind::App(Action::WhichKey),
        },
        PaletteEntry {
            label: "Switch session...".into(),
            hint: "move this terminal to another session | <leader> <leader> <leader>".into(),
            kind: PaletteKind::App(Action::SessionSwitch),
        },
        PaletteEntry {
            label: "Debug a project...".into(),
            hint: "Issei's projects and apps: start and debug them in the Editor | <leader> d p"
                .into(),
            kind: PaletteKind::App(Action::DebugProject),
        },
        PaletteEntry {
            label: "Dismiss update notice".into(),
            hint: "hide the vX.Y.Z available line on the status row | update.dismiss".into(),
            kind: PaletteKind::App(Action::UpdateDismiss),
        },
        PaletteEntry {
            label: "End this session".into(),
            hint: "closes it for good, not just detach | session.end".into(),
            kind: PaletteKind::App(Action::EndSession),
        },
        PaletteEntry {
            label: "Quit kludge".into(),
            hint: "asks first | q".into(),
            kind: PaletteKind::App(Action::Quit),
        },
    ]);

    // Per-tab jumps. Index is zero-based; the rendered shortcut is
    // 1-based to match the existing `1`..`9` muscle memory.
    for (i, name) in tab_names.iter().enumerate() {
        out.push(PaletteEntry {
            label: format!("Tab {}: {name}", i + 1),
            hint: format!("{n} / <leader> {n}", n = i + 1),
            kind: PaletteKind::Tab(i),
        });
    }

    // Chat slash-commands. Picking one focuses chat with `!cmd ` in
    // the input so the user can complete arguments. Single Enter
    // sends a no-arg command.
    for (cmd, hint) in chat_commands {
        out.push(PaletteEntry {
            label: format!("!{cmd}"),
            hint: hint.to_string(),
            kind: PaletteKind::Chat(cmd),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PaletteState {
        PaletteState::new(vec![
            PaletteEntry {
                label: "Help — show keybindings".into(),
                hint: "?".into(),
                kind: PaletteKind::App(Action::Help),
            },
            PaletteEntry {
                label: "Focus chat input".into(),
                hint: "type your prompt".into(),
                kind: PaletteKind::App(Action::ChatFocus),
            },
            PaletteEntry {
                label: "!index".into(),
                hint: "build the coder vector index".into(),
                kind: PaletteKind::Chat("index"),
            },
        ])
    }

    #[test]
    fn empty_query_lists_everything() {
        let p = fixture();
        assert_eq!(p.filtered.len(), 3);
    }

    #[test]
    fn label_match_beats_hint_match() {
        let mut p = fixture();
        p.query = "chat".into();
        p.update_filter();
        let first = p.selected().unwrap();
        assert_eq!(first.label, "Focus chat input");
    }

    #[test]
    fn hint_only_match_still_matches() {
        let mut p = fixture();
        p.query = "coder".into();
        p.update_filter();
        let first = p.selected().unwrap();
        assert_eq!(first.label, "!index");
    }

    #[test]
    fn no_matches_yields_empty() {
        let mut p = fixture();
        p.query = "xyzzy".into();
        p.update_filter();
        assert!(p.selected().is_none());
    }

    #[test]
    fn end_session_needs_a_second_answer() {
        use crossterm::event::KeyCode;
        let mut p = fixture();
        p.confirm_end = true;
        assert_eq!(p.confirm_key(KeyCode::Char('x')), ConfirmOutcome::Pending);
        assert!(p.confirm_end, "an unrelated key keeps asking");
        assert_eq!(p.confirm_key(KeyCode::Esc), ConfirmOutcome::Cancelled);
        assert!(!p.confirm_end, "Esc goes back to the list");
        p.confirm_end = true;
        assert_eq!(p.confirm_key(KeyCode::Enter), ConfirmOutcome::Confirmed);
        p.confirm_end = true;
        assert_eq!(p.confirm_key(KeyCode::Char('y')), ConfirmOutcome::Confirmed);
    }

    #[test]
    fn end_session_is_listed() {
        let entries = build_entries(&[], Vec::new());
        assert!(
            entries
                .iter()
                .any(|e| matches!(e.kind, PaletteKind::App(Action::EndSession))
                    && e.hint.contains("session.end"))
        );
    }

    #[test]
    fn cursor_wraps() {
        let mut p = fixture();
        assert_eq!(p.cursor, 0);
        p.move_cursor(-1);
        assert_eq!(p.cursor, 2);
        p.move_cursor(1);
        assert_eq!(p.cursor, 0);
    }
}
