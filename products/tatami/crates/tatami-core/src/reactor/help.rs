//! The key help on the sheet (`alt+/`, `tatami keys`): opened over a pinned
//! top level, it holds the keyboard like the overview does. It opens on
//! Here, the topic of the place it was opened from (a mode, the overview,
//! the chooser; else the everyday window keys), with every topic listed
//! beside it. Left/Right (and Tab, Up/Down) switch topic, typed text
//! filters every topic, Backspace edits, Esc clears the text and then
//! closes, Enter closes; a leader chord closes it and goes on as that
//! chord (`alt+/` only closes).

use std::time::Instant;

use tatami_keymap::{KeyChord, Level, OverlayChange};
use tatami_protocol::Action;

use super::{Reactor, key_mods};
use crate::help::{HelpAct, HelpView, help_act};
use crate::platform::{KeyDisposition, Mods, Platform};

impl<P: Platform> Reactor<P> {
    /// The keymap's state says whether the help sheet is pinned: open the
    /// help over it at the top level, drop it otherwise. It opens on
    /// `help_here` when a place asked for it (`help_from`), else on the
    /// everyday keys.
    pub(super) fn help_sync(&mut self) {
        let here = self.help_here.take();
        if self.keys.mode().is_none() && self.keys.pinned() {
            if self.help_view.is_none() {
                let leader = self.leader_words();
                let here = here
                    .unwrap_or_else(|| tatami_help::here(&self.keymap, tatami_help::Place::Normal));
                self.help_view = Some(HelpView::new(&self.keymap, &leader, &here));
                // The which-key sheet may already be up (alt held past the
                // delay): it is replaced, not kept.
                self.set_overlay(OverlayChange::Show(tatami_keymap::Level::Top));
            }
        } else {
            self.help_view = None;
        }
    }

    /// Open the help on `here`'s topic from a place that has the keyboard
    /// (a mode, the overview, the chooser): leave it, pin the top level
    /// and open. The key's release is owed a swallow.
    pub(super) fn help_from(&mut self, here: tatami_help::Place<'_>, key: KeyChord, now: Instant) {
        let topic = tatami_help::here(&self.keymap, here);
        // Whatever had the sheet is put away now, as its own close does
        // (the overview un-peeks), before the help takes the sheet.
        let _ = self.keys.enter_mode(None, now);
        self.overlay_pending = None;
        self.apply_overlay(OverlayChange::Hide);
        let ch = self.keys.pin();
        self.set_overlay(ch);
        self.keys.owe_release(key.key);
        self.help_here = Some(topic);
        self.help_sync();
    }

    /// A key the sheets answer before the keymap does: the one-line
    /// sheet's step keys while it is up (keys the keymap leaves unbound,
    /// so no binding changes), and in a mode the help chord when the mode
    /// does not bind it (the mode's line ends in `alt+/ keys`), which
    /// opens the help on that mode's keys.
    pub(super) fn sheet_key(&mut self, chord: KeyChord, now: Instant) -> Option<KeyDisposition> {
        if self.overview || self.prompt.is_some() || self.info.is_some() || self.help_view.is_some()
        {
            return None;
        }
        let level = self.keys.level();
        if let Level::Mode(m) = &level
            && !self.keymap.is_passthrough(m)
            && self.is_help_chord(&chord)
            && self.keymap.mode(m).is_some_and(|mm| {
                let bare = KeyChord::new(chord.key, chord.mods.without(self.keys.leader()));
                mm.get(&chord).is_none() && mm.get(&bare).is_none()
            })
        {
            let m = m.clone();
            self.help_from(tatami_help::Place::Mode(&m), chord, now);
            return Some(KeyDisposition::Swallow);
        }
        if !self.keys.sheet_visible() {
            return None;
        }
        let by = tatami_help::line::step_of(&self.keymap, &level, chord);
        if by == 0 {
            return None;
        }
        self.sheet_step += by;
        self.keys.owe_release(chord.key);
        self.set_overlay(OverlayChange::Show(level));
        Some(KeyDisposition::Swallow)
    }

    /// Whether `chord` is the chord that opens the help (`alt+/`).
    pub(super) fn is_help_chord(&self, chord: &KeyChord) -> bool {
        chord.mods.contains(self.keys.leader())
            && self
                .keymap
                .lookup_direct(chord)
                .is_some_and(|a| matches!(a, [Action::Help]))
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
                let toggles = self.is_help_chord(&chord);
                close(self);
                return toggles.then_some(KeyDisposition::Swallow);
            }
        }
        let view = self.help_view.as_mut()?;
        let Some(k) = key else {
            return Some(KeyDisposition::Swallow);
        };
        let mut shut = false;
        match help_act(k, mods.shift) {
            HelpAct::NextTopic => view.nav.next_topic(&view.help),
            HelpAct::PrevTopic => view.nav.prev_topic(&view.help),
            HelpAct::Clear => {
                shut = view.nav.clear_or_close() == klug_help::Escape::Closed;
            }
            HelpAct::Close => shut = true,
            HelpAct::Edit => view.nav.backspace(),
            HelpAct::Type => match k {
                tatami_keymap::KeyName::Char(c) if mods.shift && c.is_alphabetic() => {
                    for u in c.to_uppercase() {
                        view.nav.type_char(u);
                    }
                }
                tatami_keymap::KeyName::Char(c) => view.nav.type_char(c),
                _ => view.nav.type_char(' '),
            },
            HelpAct::Nothing => {}
        }
        if shut {
            close(self);
        } else {
            self.set_overlay(OverlayChange::Show(tatami_keymap::Level::Top));
        }
        Some(KeyDisposition::Swallow)
    }
}
