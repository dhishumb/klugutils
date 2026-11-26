//! Keys. Three mechanisms, because X hands a window manager no tap:
//!
//! - bound chords are passive grabs on the root window, so exactly those
//!   keys are ours and every other key goes to the focused app untouched;
//! - the leader held alone is read from XKB state notifications, which
//!   report modifiers to any client without grabbing anything;
//! - while something has the whole keyboard (a mode, the overview, a
//!   prompt, a pinned sheet) the keyboard is actively grabbed.
//!
//! The reactor says which applies through `Platform::set_key_scope`.

use tatami_core::{KeyScope, Mods, RawKeyEvent};
use tatami_keymap::keycode::evdev::keycodes_of;
use x11rb::CURRENT_TIME;
use x11rb::connection::Connection;
use x11rb::protocol::xkb::{
    self, BoolCtrl, ConnectionExt as _, EventType, MapPart, PerClientFlag, SelectEventsAux,
    SelectEventsAuxStateNotify, StatePart,
};
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, GrabStatus, ModMask};

use crate::wm::{Shared, XResult};

/// What the keyboard half of the platform remembers.
#[derive(Default)]
pub(crate) struct Keys {
    /// The keyboard is actively grabbed (the core asked for every key).
    pub(crate) all: bool,
    /// Modifiers as last reported, so only changes become `Flags`.
    mods: Mods,
    /// The key whose press we saw last and that is still down: a second
    /// press without a release is auto-repeat (detectable repeat is on).
    down: Option<u8>,
    /// Held while dragging, it moves (left button) or resizes (right
    /// button) the window under the pointer.
    pub(crate) leader: tatami_keymap::Mods,
}

impl Keys {
    /// The leader, and nothing else that counts, is held in `state`.
    pub(crate) fn leader_held(&self, state: u16) -> bool {
        let leader = mask_from_mods(self.leader);
        leader != 0 && state & (SHIFT | CONTROL | MOD1 | MOD4) == leader
    }
}

const DEVICE: xkb::DeviceSpec = 0x100; // XkbUseCoreKbd
const SHIFT: u16 = 1;
const LOCK: u16 = 1 << 1;
const CONTROL: u16 = 1 << 2;
const MOD1: u16 = 1 << 3;
/// NumLock, on every layout xkeyboard-config ships.
const MOD2: u16 = 1 << 4;
const MOD4: u16 = 1 << 6;

pub(crate) fn mods_from_mask(mask: u16) -> Mods {
    Mods {
        alt: mask & MOD1 != 0,
        shift: mask & SHIFT != 0,
        ctrl: mask & CONTROL != 0,
        cmd: mask & MOD4 != 0,
    }
}

fn mask_from_mods(m: tatami_keymap::Mods) -> u16 {
    [
        (m.alt, MOD1),
        (m.shift, SHIFT),
        (m.ctrl, CONTROL),
        (m.cmd, MOD4),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |acc, (_, bit)| acc | bit)
}

impl Shared {
    /// Ask XKB for modifier changes and for auto-repeat without the
    /// synthetic releases. Without XKB there is no which-key delay and no
    /// repeat flag, but chords still work.
    pub(crate) fn init_keys(&self) -> XResult<()> {
        if !self.conn.xkb_use_extension(1, 0)?.reply()?.supported {
            tracing::warn!("XKB not supported: no which-key sheet on hold");
            return Ok(());
        }
        self.conn
            .xkb_per_client_flags(
                DEVICE,
                PerClientFlag::DETECTABLE_AUTO_REPEAT,
                PerClientFlag::DETECTABLE_AUTO_REPEAT,
                BoolCtrl::default(),
                BoolCtrl::default(),
                BoolCtrl::default(),
            )?
            .reply()?;
        let details = SelectEventsAux::new().state_notify(SelectEventsAuxStateNotify {
            affect_state: StatePart::MODIFIER_STATE,
            state_details: StatePart::MODIFIER_STATE,
        });
        self.conn.xkb_select_events(
            DEVICE,
            EventType::default(),
            EventType::default(),
            MapPart::default(),
            MapPart::default(),
            &details,
        )?;
        Ok(())
    }

    /// Take the whole keyboard; `false` when another client holds it (a
    /// screen locker, a menu). The watchdog lets go of it if the main
    /// thread gets stuck while it is held (`watchdog.rs`).
    pub(crate) fn grab_keyboard(&self) -> XResult<bool> {
        let status = self
            .conn
            .grab_keyboard(
                false,
                self.root,
                CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .reply()?
            .status;
        if status != GrabStatus::SUCCESS {
            tracing::warn!(?status, "keyboard not grabbed");
        }
        Ok(status == GrabStatus::SUCCESS)
    }

    pub(crate) fn set_key_scope(&self, scope: &KeyScope) -> XResult<()> {
        match scope {
            KeyScope::All => {
                let held = self.grab_keyboard()?;
                self.keys.borrow_mut().all = held;
            }
            KeyScope::Chords(chords) => {
                if std::mem::take(&mut self.keys.borrow_mut().all) {
                    self.conn.ungrab_keyboard(CURRENT_TIME)?;
                }
                self.conn.ungrab_key(0u8, self.root, ModMask::ANY)?;
                for c in chords {
                    let mods = mask_from_mods(c.mods);
                    for code in keycodes_of(c.key) {
                        // CapsLock and NumLock are modifiers to X; a chord
                        // must answer whatever their state.
                        for locks in [0, LOCK, MOD2, LOCK | MOD2] {
                            self.conn.grab_key(
                                false,
                                self.root,
                                ModMask::from(mods | locks),
                                code as u8,
                                GrabMode::ASYNC,
                                GrabMode::ASYNC,
                            )?;
                        }
                    }
                }
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    pub(crate) fn on_key_press(&self, keycode: u8, state: u16) {
        let repeat = self.keys.borrow_mut().down.replace(keycode) == Some(keycode);
        self.key(RawKeyEvent::Down {
            keycode: keycode.into(),
            mods: mods_from_mask(state),
            repeat,
        });
    }

    pub(crate) fn on_key_release(&self, keycode: u8, state: u16) {
        self.keys.borrow_mut().down.take_if(|d| *d == keycode);
        self.key(RawKeyEvent::Up {
            keycode: keycode.into(),
            mods: mods_from_mask(state),
        });
    }

    pub(crate) fn on_xkb_state(&self, mask: u16) {
        let mods = mods_from_mask(mask);
        if std::mem::replace(&mut self.keys.borrow_mut().mods, mods) != mods {
            self.key(RawKeyEvent::Flags { mods });
        }
    }

    /// Hand a key to the reactor. Its answer is not ours to act on: a key
    /// we were sent is a key we grabbed, and the app never sees it.
    fn key(&self, ev: RawKeyEvent) {
        let Some(mut sink) = self.key_sink.borrow_mut().take() else {
            return;
        };
        sink(ev);
        self.key_sink.borrow_mut().get_or_insert(sink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_masks_round_trip() {
        let m = tatami_keymap::Mods {
            alt: true,
            shift: true,
            ctrl: false,
            cmd: false,
        };
        assert_eq!(mask_from_mods(m), MOD1 | SHIFT);
        let back = mods_from_mask(mask_from_mods(m) | LOCK | MOD2);
        assert_eq!(
            (back.alt, back.shift, back.ctrl, back.cmd),
            (true, true, false, false)
        );
        assert!(mods_from_mask(MOD4).cmd && mods_from_mask(CONTROL).ctrl);
    }
}
