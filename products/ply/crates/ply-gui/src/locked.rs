//! Saved sessions locked: what a window shows while plyd runs with its
//! state locked, and when it asks plyd again.
//!
//! A daemon that can't read the state key (a new build the keychain
//! hasn't been told about yet, a locked keychain, an ssh login) runs with
//! persistence off, and none of the saved sessions are listed: the window
//! comes up on one fresh session and looks exactly as if every session had
//! been deleted, and the only place that said otherwise was the last line
//! of `ply ls`. So every window says so in a band of its own
//! (`Renderer::set_banner`) for as long as it is true, the sidebar says it
//! at its foot, and `ply ls` and `ply attach` say it on stderr.
//!
//! The window learns the state from `StoreOp::Status` on its own
//! connection, which every plyd since 3.0 answers: once per attach, then
//! every `POLL` while it isn't open. No protocol change, so a window on a
//! daemon of another build still tells the truth. Whether the sessions
//! *count* can be said: it can't, the database is encrypted whole
//! (SQLCipher), names and all, so the words are "saved sessions", never a
//! number.

use std::time::{Duration, Instant};

use ply_protocol::StoreStatus;

/// While the state isn't known to be open, how often a window asks.
pub const POLL: Duration = Duration::from_secs(2);

/// What the window last heard about the state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Store {
    /// Not asked yet, or no answer.
    #[default]
    Unknown,
    Open,
    /// With plyd's reason, when it gave one.
    Locked(Option<String>),
}

/// What changed with an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    None,
    /// It is locked now (and wasn't known to be).
    Locked,
    /// It was locked and is open now: the saved sessions are back.
    Opened,
}

#[derive(Debug, Default)]
pub struct StoreWatch {
    store: Store,
    asked: Option<Instant>,
    /// A palette `unlock` is waiting on its answer (and maybe on the
    /// keychain's dialog).
    unlocking: bool,
}

impl StoreWatch {
    pub fn is_locked(&self) -> bool {
        matches!(self.store, Store::Locked(_))
    }

    /// `ply store status`'s answer, as the daemon gave it.
    pub fn heard(&mut self, st: &StoreStatus) -> Change {
        let now = if st.state == "open" {
            Store::Open
        } else {
            Store::Locked(st.reason.clone())
        };
        let was_locked = self.is_locked();
        self.store = now;
        match (was_locked, self.is_locked()) {
            (true, false) => Change::Opened,
            (false, true) => Change::Locked,
            _ => Change::None,
        }
    }

    /// A status request just went out.
    pub fn asked(&mut self, now: Instant) {
        self.asked = Some(now);
    }

    /// When to ask again: never while open (a daemon that restarts or
    /// swaps reattaches the window, and that asks), else every `POLL`.
    /// The moment the state opens, from any window or `ply store unlock`
    /// in a terminal, every window's band goes within a poll.
    pub fn due(&self, now: Instant) -> Option<Instant> {
        match self.store {
            Store::Open => None,
            _ => Some(self.asked.map_or(now, |t| t + POLL)),
        }
    }

    pub fn unlocking(&self) -> bool {
        self.unlocking
    }

    pub fn set_unlocking(&mut self, on: bool) {
        self.unlocking = on;
    }

    /// The window's band, or `None` for none. `palette`: the key that
    /// opens the command palette, spelled out, when one is bound.
    pub fn banner(&self, palette: Option<&str>) -> Option<String> {
        if !self.is_locked() {
            return None;
        }
        if self.unlocking {
            return Some(unlocking_line().into());
        }
        Some(format!(
            "Saved sessions are locked, not lost. Nothing is being saved. To open them: {}, or run ply store unlock",
            how_to_unlock(palette)
        ))
    }

    /// The sidebar's foot line while locked.
    pub fn sidebar_line(&self, palette: Option<&str>) -> Option<String> {
        self.is_locked().then(|| {
            format!(
                "Saved sessions are locked, not lost; they show here once unlocked: {}",
                how_to_unlock(palette)
            )
        })
    }
}

/// `Command+:, then unlock`; `unlock in the palette` with no key for it.
fn how_to_unlock(palette: Option<&str>) -> String {
    match palette {
        Some(k) => format!("{k}, then unlock"),
        None => "unlock in the command palette".into(),
    }
}

fn unlocking_line() -> &'static str {
    if cfg!(target_os = "macos") {
        "Unlocking saved sessions… macOS may ask to use the keychain: choose Always Allow"
    } else {
        "Unlocking saved sessions… the keyring may ask for its password"
    }
}

/// `unlock` with the state already open: it still has this build read the
/// key itself, so its next cold start needs nothing from anyone.
pub fn checking_key_line() -> &'static str {
    if cfg!(target_os = "macos") {
        "unlock: checking this build can read the saved sessions' key… macOS may ask: choose Always Allow"
    } else {
        "unlock: checking this build can read the saved sessions' key… the keyring may ask for its password"
    }
}

/// `ply ls` and `ply attach` on stderr while locked. Starts with
/// `state: locked`, which Pluck looks for.
pub const CLI_LINE: &str = "state: locked — saved sessions are locked, not lost; nothing is being saved until they are unlocked (run: ply store unlock, or `unlock` in a window's command palette)";

/// The notice once they are open again.
pub fn opened_notice(sessions: u32) -> String {
    match sessions {
        0 => "saved sessions unlocked: saving again".into(),
        1 => "saved sessions unlocked: 1 saved session is back, and saving again".into(),
        n => format!("saved sessions unlocked: {n} saved sessions are back, and saving again"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str, reason: Option<&str>) -> StoreStatus {
        StoreStatus {
            state: state.into(),
            reason: reason.map(String::from),
            db: "/x/state.db".into(),
            keystore: "test".into(),
            account: "a".into(),
            sessions: 3,
            recovery: "none".into(),
            recipient: None,
            sealed_to: None,
            blob: None,
        }
    }

    #[test]
    fn the_band_is_up_exactly_while_locked_and_says_not_lost_and_how() {
        let mut w = StoreWatch::default();
        assert_eq!(w.banner(Some("Command+:")), None, "unknown: nothing said");
        assert_eq!(
            w.heard(&status("locked", Some("keychain: no"))),
            Change::Locked
        );
        let b = w.banner(Some("Command+:")).unwrap();
        assert!(b.starts_with("Saved sessions are locked, not lost."), "{b}");
        assert!(b.contains("Nothing is being saved"), "{b}");
        assert!(b.contains("Command+:, then unlock"), "{b}");
        assert!(b.contains("ply store unlock"), "{b}");
        // No key bound to the palette: the words still say where.
        assert!(
            w.banner(None)
                .unwrap()
                .contains("unlock in the command palette")
        );
        // The same answer again changes nothing.
        assert_eq!(w.heard(&status("locked", None)), Change::None);
        assert_eq!(w.heard(&status("open", None)), Change::Opened);
        assert_eq!(w.banner(Some("Command+:")), None);
        assert_eq!(w.sidebar_line(Some("Command+:")), None);
        // Open from the start is no change worth a notice.
        let mut fresh = StoreWatch::default();
        assert_eq!(fresh.heard(&status("open", None)), Change::None);
    }

    #[test]
    fn while_unlocking_the_band_says_what_the_keychain_may_ask() {
        let mut w = StoreWatch::default();
        w.heard(&status("locked", None));
        w.set_unlocking(true);
        let b = w.banner(Some("Command+:")).unwrap();
        assert!(b.starts_with("Unlocking saved sessions"), "{b}");
        w.set_unlocking(false);
        assert!(w.banner(Some("Command+:")).unwrap().contains("not lost"));
    }

    #[test]
    fn it_asks_until_the_state_is_open_and_then_stops() {
        let t0 = Instant::now();
        let mut w = StoreWatch::default();
        assert_eq!(w.due(t0), Some(t0), "never asked: now");
        w.asked(t0);
        assert_eq!(w.due(t0), Some(t0 + POLL));
        w.heard(&status("locked", None));
        assert_eq!(w.due(t0), Some(t0 + POLL), "locked: keeps asking");
        w.heard(&status("open", None));
        assert_eq!(w.due(t0), None, "open: nothing to ask");
    }

    /// The band names the key the keymap really has for the palette, as
    /// the user guide quotes it.
    #[test]
    fn the_band_names_the_palettes_key() {
        for preset in ["ply", "zellij"] {
            let km = crate::keymap::Keymap::preset(preset);
            let key = km.key_for(None, |a| *a == ply_palette::Action::Palette);
            assert_eq!(
                key,
                Some(format!("{}:", crate::keymap::CMD_WORD)),
                "{preset}"
            );
        }
    }

    #[test]
    fn the_lines_people_read() {
        // Pluck reads `ply ls`'s stderr for this prefix.
        assert!(CLI_LINE.starts_with("state: locked"));
        assert!(CLI_LINE.contains("not lost") && CLI_LINE.contains("ply store unlock"));
        let mut w = StoreWatch::default();
        w.heard(&status("locked", None));
        let s = w.sidebar_line(Some("Command+:")).unwrap();
        assert!(s.contains("not lost") && s.contains("Command+:, then unlock"));
        assert_eq!(opened_notice(0), "saved sessions unlocked: saving again");
        assert!(opened_notice(4).contains("4 saved sessions are back"));
    }
}
