//! Sources: the lists the panel can show (decision 1 of the launcher
//! plan). A source gives rows for a query and says what picking a row
//! does; the panel (`app.rs`) owns search, keys, placement and painting.
//!
//! The clipboard (four sections), notes (3.5.0, flat, from `notes.rs`),
//! running processes (flat, refreshed while open), Tatami's windows (3.5.0,
//! macOS, only when the `tatami` CLI is found) and a transient `pluck
//! menu` (flat, lines from stdin, present only while one is pending). The
//! panel's root lists them in `Registry` order.

pub mod clipboard;
pub mod menu;
pub mod notes;
pub mod processes;
pub mod tatami;

use crate::app::Row;

pub use clipboard::ClipboardSource;
pub use menu::MenuSource;
pub use notes::NotesSource;
pub use processes::ProcessSource;
pub use tatami::{TatamiSource, TatamiThen};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceId {
    Clipboard,
    Notes,
    Processes,
    Tatami,
    Menu,
}

impl SourceId {
    /// The word the log uses (`panel shown (clipboard, 8 rows)`).
    pub fn log_name(self) -> &'static str {
        match self {
            SourceId::Clipboard => "clipboard",
            SourceId::Notes => "notes",
            SourceId::Processes => "processes",
            SourceId::Tatami => "tatami",
            SourceId::Menu => "menu",
        }
    }
}

/// What picking a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Paste (or copy) the clipboard row: the panel's original behaviour.
    Paste,
    /// Answer the pending `pluck menu` with this line.
    Pick(String),
    /// Open this source (a root row).
    Drill(SourceId),
    /// Send SIGTERM (or SIGKILL with `force`) and stay open.
    Signal {
        pid: u32,
        force: bool,
    },
    /// Open the note editor on this note.
    OpenNote(u64),
    /// Hide, then `tatami focus --window-id <handle>` and the follow-up.
    Tatami {
        handle: u64,
        then: TatamiThen,
    },
    /// Stay open and rebuild the rows. Nothing returns it in phase one; a
    /// phase-two `Run` item with `keep_open` will.
    #[allow(dead_code)]
    Refresh,
    Nothing,
}

pub trait Source {
    fn id(&self) -> SourceId;
    fn name(&self) -> &str;
    /// Section names for the tab strip; empty for a flat source.
    fn sections(&self) -> &[&str];
    /// The rows of `section` matching `query` (already trimmed; matching
    /// is case-insensitive).
    fn rows(&self, section: usize, query: &str) -> Vec<Row>;
    fn activate(&self, row: &Row) -> Action;
    /// The search field's hint inside this source.
    fn hint(&self) -> String {
        format!("Search {}", self.name())
    }
}

/// The sources in root order: Clipboard, Notes, Processes, Tatami (when its
/// CLI was found), then Menu while one is pending. The fields are typed because the panel drives a few
/// source-specific things (the clipboard's snapshot, the process refresh,
/// the menu's answer); everything else goes through `Source`.
pub struct Registry {
    pub clipboard: ClipboardSource,
    pub notes: NotesSource,
    pub processes: ProcessSource,
    pub tatami: Option<TatamiSource>,
    pub menu: Option<MenuSource>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::with_tatami(tatami::detect())
    }

    /// The registry with the `tatami` CLI at `bin` (None: no Tatami source).
    pub fn with_tatami(bin: Option<std::path::PathBuf>) -> Registry {
        Registry {
            clipboard: ClipboardSource::default(),
            notes: NotesSource::default(),
            processes: ProcessSource::new(),
            tatami: bin.map(TatamiSource::new),
            menu: None,
        }
    }

    /// Every source, in root order.
    pub fn sources(&self) -> Vec<&dyn Source> {
        let mut v: Vec<&dyn Source> = vec![&self.clipboard, &self.notes, &self.processes];
        if let Some(t) = &self.tatami {
            v.push(t);
        }
        if let Some(m) = &self.menu {
            v.push(m);
        }
        v
    }

    pub fn get(&self, id: SourceId) -> Option<&dyn Source> {
        self.sources().into_iter().find(|s| s.id() == id)
    }
}

/// Rows the root lists when the panel opens on it (no query: one per
/// source), for the native show path. Safe from any thread.
pub fn root_len_on_show() -> usize {
    3 + usize::from(tatami::detect().is_some()) + usize::from(menu::pending_len().is_some())
}

/// Case-insensitive substring match; `q` is lowercased already.
pub(crate) fn matches(text: &str, q: &str) -> bool {
    q.is_empty() || text.to_lowercase().contains(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Line { text, .. } => text.clone(),
                _ => panic!("menu rows are lines"),
            })
            .collect()
    }

    #[test]
    fn menu_source_filters_and_picks() {
        let m = MenuSource::new(0, vec!["alpha".into(), "beta".into(), "gamma".into()], None);
        assert_eq!(m.id(), SourceId::Menu);
        assert!(m.sections().is_empty(), "a menu is flat");
        assert_eq!(texts(&m.rows(0, "")), ["alpha", "beta", "gamma"]);
        let hits = m.rows(0, "ET");
        assert_eq!(texts(&hits), ["beta"], "case-insensitive substring");
        assert_eq!(m.activate(&hits[0]), Action::Pick("beta".into()));
    }

    #[test]
    fn registry_order_is_clipboard_notes_processes_then_menu() {
        let mut r = Registry::with_tatami(None);
        let ids = |r: &Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
        assert_eq!(
            ids(&r),
            [SourceId::Clipboard, SourceId::Notes, SourceId::Processes]
        );
        r.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        assert_eq!(
            ids(&r),
            [
                SourceId::Clipboard,
                SourceId::Notes,
                SourceId::Processes,
                SourceId::Menu
            ]
        );
        assert_eq!(r.get(SourceId::Menu).map(|s| s.name()), Some("Menu"));
    }
}

#[cfg(test)]
mod tatami_order {
    use super::*;

    #[test]
    fn tatami_sits_after_processes_and_before_the_menu() {
        let ids = |r: &Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
        let mut r = Registry::with_tatami(Some("/x/tatami".into()));
        r.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        assert_eq!(
            ids(&r),
            [
                SourceId::Clipboard,
                SourceId::Notes,
                SourceId::Processes,
                SourceId::Tatami,
                SourceId::Menu
            ]
        );
        // A missing binary: no Tatami source at all.
        let r = Registry::with_tatami(None);
        assert!(r.get(SourceId::Tatami).is_none());
    }
}
