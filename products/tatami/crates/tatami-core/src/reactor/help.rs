//! The key help on the sheet (`alt+/`, `tatami keys`): opened over a pinned
//! top level, it holds the keyboard like the overview does. It opens short
//! (modes one line each); typed text filters the whole help, Backspace
//! edits, Esc clears the text (back to short) and then closes, Enter
//! closes; a leader chord closes it and goes on as that chord (`alt+/`
//! only closes).

use std::time::Instant;

use tatami_keymap::{KeyChord, KeyName, OverlayChange};
use tatami_protocol::Action;

use super::{Reactor, key_mods};
use crate::help::HelpView;
use crate::platform::{KeyDisposition, Mods, Platform};

impl<P: Platform> Reactor<P> {
    /// The keymap's state says whether the help sheet is pinned: open the
    /// help over it at the top level, drop it otherwise.
    pub(super) fn help_sync(&mut self) {
        if self.keys.mode().is_none() && self.keys.pinned() {
            if self.help_view.is_none() {
                let leader = self.leader_words();
                self.help_view = Some(HelpView::new(&self.keymap, &leader));
                // The which-key sheet may already be up (alt held past the
                // delay): it is replaced, not kept.
                self.set_overlay(OverlayChange::Show(tatami_keymap::Level::Top));
            }
        } else {
            self.help_view = None;
        }
    }

    /// A key while the help is open. `None`: the help closed and the key
    /// goes on as a normal key.
    pub(super) fn help_key(
        &mut self,
        keycode: u16,
        mods: Mods,
        now: Instant,
    ) -> Option<KeyDisposition> {
        let key = self.p.keyname(keycode);
        let close = |r: &mut Self| {
            r.help_view = None;
            let ch = r.keys.enter_mode(None, now);
            r.set_overlay(ch);
        };
        let leader = self.keys.leader();
        if leader.any()
            && let Some(k) = key
        {
            let chord = KeyChord::new(k, key_mods(mods));
            if chord.mods.contains(leader) {
                let toggles = self
                    .keymap
                    .lookup_direct(&chord)
                    .is_some_and(|a| a.iter().any(|a| matches!(a, Action::Help)));
                close(self);
                return toggles.then_some(KeyDisposition::Swallow);
            }
        }
        let view = self.help_view.as_mut()?;
        let shut = match key {
            Some(KeyName::Escape) if view.query.is_empty() => true,
            Some(KeyName::Escape) => {
                view.query.clear();
                false
            }
            Some(KeyName::Enter) => true,
            Some(KeyName::Backspace) => {
                view.query.pop();
                false
            }
            Some(KeyName::Space) => {
                view.query.push(' ');
                false
            }
            Some(KeyName::Char(c)) => {
                if mods.shift && c.is_alphabetic() {
                    view.query.extend(c.to_uppercase());
                } else {
                    view.query.push(c);
                }
                false
            }
            _ => false,
        };
        if shut {
            close(self);
        } else {
            self.set_overlay(OverlayChange::Show(tatami_keymap::Level::Top));
        }
        Some(KeyDisposition::Swallow)
    }
}
