//! Unreleased: the panel's side of `sources::sweep` ("we should not be
//! holding on for things more than a day", the user).
//!
//! A hidden eframe window runs no frame, but it does run `App::logic`
//! (no egui pass, nothing painted) when something asks for a repaint.
//! `alarm` is a thread that asks once an hour, and once `VALUES_HOLD`
//! after each hide; `tick` (from `logic`, so also on every shown frame)
//! then sweeps every source once an hour and, the panel hidden long
//! enough, drops the values listings showed. Nothing else wakes.
//!
//! What the panel holds of each source (`held`) is never swept: the rows
//! it shows and each row's level below, the open detail, and a tucked or
//! set-aside view's level, rows and detail.

use std::sync::mpsc::RecvTimeoutError;

use super::*;
use crate::sources::sweep::{self, InUse};

/// The alarm thread: wakes the event loop once an hour, and at each
/// instant sent to it. Ends when the panel is gone (its sender dropped).
pub(super) fn alarm(ctx: egui::Context) -> Option<Sender<Instant>> {
    let (tx, rx) = mpsc::channel::<Instant>();
    std::thread::Builder::new()
        .name("sweep alarm".into())
        .spawn(move || {
            let mut hourly = Instant::now() + sweep::EVERY;
            let mut extra: Option<Instant> = None;
            loop {
                let next = extra.map_or(hourly, |e| e.min(hourly));
                match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(at) => extra = Some(extra.map_or(at, |e| e.min(at))),
                    Err(RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        if now >= hourly {
                            hourly = now + sweep::EVERY;
                        }
                        if extra.is_some_and(|e| now >= e) {
                            extra = None;
                        }
                        ctx.request_repaint();
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .map_err(|e| say!("sweep: no alarm thread ({e}); sweeps run on shown frames only"))
        .ok()
        .map(|_| tx)
}

impl PluckApp {
    /// Each `logic` call (a hidden window's wake, or a shown frame): the
    /// hourly sweep when due, and the values dropped once the panel has
    /// been hidden `VALUES_HOLD`. `now` is the clock (tests pass theirs).
    pub(super) fn tick(&mut self, now: Instant) {
        if now.saturating_duration_since(self.swept_at) >= sweep::EVERY {
            self.sweep_sources(now);
        }
        if !self.visible
            && !self.values_forgotten
            && self
                .hidden_at
                .is_some_and(|h| now.saturating_duration_since(h) >= sweep::VALUES_HOLD)
        {
            self.forget_values();
        }
    }

    /// The panel hid (or tucked away) at `now`: the values clock starts.
    pub(super) fn hidden_now(&mut self, now: Instant) {
        self.hidden_at = Some(now);
        self.values_forgotten = false;
        if let Some(a) = &self.alarm {
            let _ = a.send(now + sweep::VALUES_HOLD + Duration::from_secs(1));
        }
    }

    pub(super) fn forget_values(&mut self) {
        self.values_forgotten = true;
        let ids: Vec<SourceId> = self.registry.sources().iter().map(|s| s.id()).collect();
        for id in ids {
            if let Some(s) = self.registry.get_mut(id) {
                s.forget_values();
            }
        }
        *self.rows_cache.borrow_mut() = rows::RowsCache::default();
        say!("sweep: values listed before the panel hid are dropped");
    }

    /// Sweep every source at `now`, each told what the panel holds of it.
    pub(super) fn sweep_sources(&mut self, now: Instant) {
        self.swept_at = now;
        let held = self.held();
        let ids: Vec<SourceId> = self.registry.sources().iter().map(|s| s.id()).collect();
        let none = InUse::default();
        for id in ids {
            let h = held.get(&id).unwrap_or(&none);
            if let Some(s) = self.registry.get_mut(id) {
                s.sweep(now, h);
            }
        }
        // Ids it holds may have gone: the rows are built again.
        *self.rows_cache.borrow_mut() = rows::RowsCache::default();
        self.filter_for = None;
        self.filter_want = None;
        say!("sweep: ran ({} sources held)", held.len());
    }

    /// A tree source was opened: its arena is compacted when it grew.
    pub(super) fn compact_opened(&mut self, id: SourceId) {
        let held = self.held().remove(&id).unwrap_or_default();
        if let Some(s) = self.registry.get_mut(id) {
            s.compact(&held);
        }
    }

    /// What the panel holds, by source.
    pub(super) fn held(&self) -> HashMap<SourceId, InUse> {
        let mut out: HashMap<SourceId, InUse> = HashMap::new();
        // The view and its rows while shown or tucked away (a hidden
        // panel's next show starts anew).
        if self.visible || self.tucked {
            let rows = self.rows();
            self.hold_view(&mut out, &self.view, &rows);
            if let Some(d) = &self.detail {
                out.entry(d.source).or_default().ids.insert(d.id);
            }
        }
        if let Some(a) = &self.aside {
            if let View::In {
                source,
                section,
                trail,
                ..
            } = &a.view
                && let Some(s) = self.registry.get(*source)
            {
                let rows = s.rows_at(&trail.path, *section, a.query.trim());
                self.hold_view(&mut out, &a.view, &rows);
            }
            if let Some(d) = &a.detail {
                out.entry(d.source).or_default().ids.insert(d.id);
            }
        }
        out
    }

    fn hold_view(&self, out: &mut HashMap<SourceId, InUse>, view: &View, rows: &[Row]) {
        let path = view.trail().map(|t| t.path.clone()).unwrap_or_default();
        if let View::In { source, .. } = view {
            out.entry(*source).or_default().paths.push(path.clone());
        }
        for r in rows {
            let Row::Node {
                source, id, child, ..
            } = r
            else {
                continue;
            };
            let h = out.entry(*source).or_default();
            h.ids.insert(*id);
            // A row at the root's search is at its source's top.
            if let Some(c) = child {
                let mut p = if matches!(view, View::In { .. }) {
                    path.clone()
                } else {
                    Vec::new()
                };
                p.push(*c);
                h.paths.push(p);
            }
        }
    }
}
