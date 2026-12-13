//! Restoring a saved layout and taking the snapshot it comes from.
//!
//! A restore rebuilds every saved workspace tree with `Pending` leaves, one
//! per saved window ("spec"), so the layout has its final shape before the
//! windows exist. Live windows are matched to specs by `matcher::score`
//! (global best-first; ties go to the earlier spec in tree order), missing
//! apps are launched, and each `WindowCreated` during the session is tried
//! against the remaining specs. An app's specs expire `restore.timeout_s`
//! after the last sign of it; their placeholders are pruned.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use tatami_protocol::Layout;

use tatami_protocol::{IpcEvent, Rect};
use tatami_state::{
    MatchInput, STATE_VERSION, SavedFloating, SavedMonitor, SavedNode, SavedState, SavedWindow,
    SavedWorkspace, score,
};

use super::{Outcome, Reactor, fit_into};
use crate::ids::{MonitorId, NodeId, WindowId, WorkspaceId};
use crate::platform::Platform;
use crate::tree::{Leaf, NodeKind};
use crate::window::{Window, WindowKind};

#[derive(Debug, Clone)]
pub(super) struct Spec {
    saved: SavedWindow,
    ws: WorkspaceId,
    /// The placeholder leaf of a tiled spec; `None` for a floating one.
    leaf: Option<NodeId>,
    float: Option<Rect>,
    /// A floating spec whose float was settled (`SavedFloating::stays`).
    stays: bool,
    /// The saved workspace's focused window.
    focus: bool,
    /// Bundle id, or app name for apps without one.
    key: String,
    /// Kept for this window, which is leaving native fullscreen: no
    /// other window takes the slot and no deadline prunes it.
    held: Option<WindowId>,
}

/// What a restore waits for, for a slot no window took yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Await {
    /// Missing apps are launched (per `restore.launch_apps`) and every
    /// slot waits `restore.timeout_s` (a profile, a start).
    Launch,
    /// Nothing is launched; a slot of an app that is running waits
    /// `restore.timeout_s` for its window (shown late, behind a lock,
    /// on a monitor still waking), one of an app that is not running
    /// goes at once (a desk).
    Running,
    /// Every slot no window took goes at once (a hot swap's start).
    Nothing,
}

#[derive(Debug, Default)]
pub(super) struct RestoreSession {
    /// Ordered by id, which is tree order: ties go to the first.
    specs: BTreeMap<u32, Spec>,
    deadlines: HashMap<String, Instant>,
    launched: HashSet<String>,
    pub(super) total: usize,
    /// A desk's: the layout is asserted once more when it ends.
    desk: bool,
}

impl RestoreSession {
    pub(super) fn pending(&self) -> usize {
        self.specs.len()
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.deadlines.values().min().copied()
    }

    /// `from` was merged into `into`.
    /// Every pending app gets until `deadline` (trust just arrived).
    pub(super) fn restart_clock(&mut self, deadline: Instant) {
        for v in self.deadlines.values_mut() {
            *v = deadline;
        }
    }

    /// A slot (tiled or floating) is waiting for a window in `ws`.
    pub(super) fn holds(&self, ws: WorkspaceId) -> bool {
        self.specs.values().any(|s| s.ws == ws)
    }

    /// Best-scoring spec for a live window; ties go to the earliest spec.
    fn best(&self, input: &MatchInput<'_>) -> Option<u32> {
        let mut best: Option<(u32, u32)> = None;
        for (&id, s) in self.specs.iter().filter(|(_, s)| s.held.is_none()) {
            if let Some(sc) = score(&s.saved, input)
                && best.is_none_or(|(b, _)| sc > b)
            {
                best = Some((sc, id));
            }
        }
        best.map(|b| b.1)
    }
}

/// Leave out of `saved` the workspaces that belong only to the desk it was
/// saved on: made or named by hand (`keep`), with no window, and not named
/// by the config (`protected`). Returns their names. The reactor's
/// `desk_strays` is the same rule for the live layout.
pub(super) fn drop_desk_strays(saved: &mut SavedState, protected: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for sm in &mut saved.monitors {
        sm.workspaces.retain(|w| {
            let stray = w.keep
                && w.root.window_count() == 0
                && w.floating.is_empty()
                && !protected.contains(&w.name);
            if stray {
                out.push(w.name.clone());
            }
            !stray
        });
    }
    out
}

fn spec_key(w: &SavedWindow) -> String {
    w.bundle_id.clone().unwrap_or_else(|| w.app.clone())
}

fn match_input(w: &Window) -> MatchInput<'_> {
    MatchInput {
        bundle_id: w.bundle_id.as_deref(),
        app: &w.app_name,
        title: &w.title,
        subrole: &w.subrole,
        pid: w.pid,
        cg_id: w.handle.0,
        size: (w.frame.w, w.frame.h),
    }
}

impl<P: Platform> Reactor<P> {
    /// Run a restore session against the live state (`profile restore`):
    /// rebuild the saved trees with placeholders, re-slot every managed
    /// window that matches a spec, launch missing apps, and put windows that
    /// match nothing on their monitor's visible workspace.
    pub fn restore(&mut self, saved: SavedState, now: Instant) -> Vec<Outcome> {
        self.now = now;
        // Every running app is asked for its windows first: one shown
        // without a create event (Outlook bringing its Inbox back) was
        // never managed, its slot waited out the timeout, and the
        // neighbour then took the whole monitor. (A start has just
        // scanned.)
        self.rescan();
        self.restore_inner(saved, Await::Launch, true, false);
        self.finish()
    }

    /// A desk's layout for the monitors present (a dock or undock, or the
    /// menu). As strong as a profile's, but for launching: every running
    /// app is asked for its windows first (one shown without a create
    /// event, or missed while the monitors came up, was otherwise left
    /// where macOS put it), and a slot of an app that is running waits
    /// `restore.timeout_s` for its window as a profile's does. Nothing is
    /// launched, and a slot of an app that is not running goes at once:
    /// an app you quit at work is not brought back by coming home, nor
    /// left as a hole. With `spread` (monitors just left,
    /// `Outcome::DeskChanged`), windows the layout does not know (opened
    /// since the desk was last used) go to free workspaces as an unplug
    /// spreads them, not all into the visible one.
    /// With one window each in force (the laptop alone), what the desk
    /// put together outside workspaces made or named by hand is spread
    /// again, as the unplug itself spread it.
    pub fn restore_desk(&mut self, saved: SavedState, spread: bool, now: Instant) -> Vec<Outcome> {
        self.now = now;
        let total = saved.window_count();
        let name = saved.desk_name();
        self.rescan();
        let ok = self.restore_inner(saved, Await::Running, true, spread);
        if spread && self.one_each_on {
            self.spread_one_each_all("desk restored");
        }
        let waiting = self.restore.as_ref().map_or(0, |s| s.pending());
        match self.restore.as_mut() {
            Some(s) => s.desk = true,
            // Nothing waited for: done now.
            None if ok => self.reassert_at = Some(self.now + super::REASSERT_AFTER),
            None => {}
        }
        tracing::info!(
            desk = %name,
            saved = total,
            waiting,
            applied = ok,
            "desk restored: its saved layout is in force; {waiting} slot(s) wait for a window of a running app"
        );
        self.finish()
    }

    /// The live layout as a `SavedState`; `saved_at` is left for the daemon.
    pub fn snapshot(&self) -> SavedState {
        let monitors = self
            .order
            .iter()
            .map(|&m| {
                let info = &self.monitors[m].info;
                SavedMonitor {
                    uuid: info.uuid.clone(),
                    name: info.name.clone(),
                    frame: info.frame,
                    active: self
                        .visible_ws(m)
                        .map(|w| self.ws_name(w).to_string())
                        .unwrap_or_default(),
                    workspaces: self
                        .model
                        .workspaces_on(m)
                        .into_iter()
                        .map(|ws| self.save_ws(ws))
                        .collect(),
                }
            })
            .collect();
        SavedState {
            one_window_each: self.one_each_on,
            version: STATE_VERSION,
            saved_at: String::new(),
            model: self.model_name().to_string(),
            focused_monitor: self
                .monitors
                .get(self.focused_monitor)
                .map(|m| m.info.uuid.clone()),
            monitors,
        }
    }

    fn save_ws(&self, ws: WorkspaceId) -> SavedWorkspace {
        let w = &self.workspaces[ws];
        let focused = w
            .focused
            .and_then(|f| self.tree.leaves(w.root).iter().position(|&l| l == f));
        let mut floating: Vec<SavedFloating> = w
            .floating
            .iter()
            .map(|&id| {
                let m = &self.wins[id];
                SavedFloating {
                    window: self.saved_window(id),
                    frame: m.float_frame.unwrap_or(m.w.frame),
                    // Floated on its own word and still being asked again:
                    // a launch-time answer, not yet the window's kind.
                    stays: m.shape_until.is_none_or(|t| t <= self.now),
                }
            })
            .collect();
        if let Some(s) = &self.restore {
            floating.extend(s.specs.values().filter(|sp| sp.ws == ws).filter_map(|sp| {
                sp.float.map(|frame| SavedFloating {
                    window: sp.saved.clone(),
                    frame,
                    stays: sp.stays,
                })
            }));
        }
        // A window in native fullscreen is on no tree, and left out it
        // was a window the layout had never heard of when it came back:
        // it is saved as a tile of its workspace, which is what a
        // restore makes of it.
        let mut root = self.save_node(w.root);
        let held = |id: WindowId| {
            self.restore
                .as_ref()
                .is_some_and(|s| s.specs.values().any(|sp| sp.held == Some(id)))
        };
        if let SavedNode::Container { children, .. } = &mut root {
            children.extend(
                self.wins
                    .iter()
                    .filter(|(id, m)| {
                        m.ws == ws && m.w.kind == WindowKind::NativeFullscreen && !held(*id)
                    })
                    .map(|(id, _)| SavedNode::Window {
                        weight: 1.0,
                        window: self.saved_window(id),
                    }),
            );
        }
        SavedWorkspace {
            name: self.ws_name(ws).to_string(),
            root,
            floating,
            focused,
            keep: self.model.is_kept(ws),
        }
    }

    fn save_node(&self, n: NodeId) -> SavedNode {
        let node = self.tree.node(n);
        let weight = node.weight;
        match &node.kind {
            NodeKind::Container {
                layout, children, ..
            } => SavedNode::Container {
                layout: *layout,
                weight,
                ratio: node.ratio,
                children: children.iter().map(|&c| self.save_node(c)).collect(),
            },
            NodeKind::Leaf(Leaf::Window(id)) => SavedNode::Window {
                weight,
                window: self.saved_window(*id),
            },
            NodeKind::Leaf(Leaf::Pending(s)) => SavedNode::Window {
                weight,
                window: self
                    .restore
                    .as_ref()
                    .and_then(|r| r.specs.get(s))
                    .map(|sp| sp.saved.clone())
                    .unwrap_or(SavedWindow {
                        bundle_id: None,
                        app: String::new(),
                        title: String::new(),
                        subrole: String::new(),
                        pid: None,
                        cg_id: None,
                        size: None,
                    }),
            },
        }
    }

    fn saved_window(&self, id: WindowId) -> SavedWindow {
        let w = &self.wins[id].w;
        let size = self.wins[id].float_frame.unwrap_or(w.frame);
        SavedWindow {
            bundle_id: w.bundle_id.clone(),
            app: w.app_name.clone(),
            title: w.title.clone(),
            subrole: w.subrole.clone(),
            pid: Some(w.pid),
            cg_id: Some(w.handle.0),
            size: Some((size.w, size.h)),
        }
    }

    /// uuid, else name, else frame size, else the focused/main monitor.
    fn map_monitor(&self, sm: &SavedMonitor) -> MonitorId {
        let find = |f: &dyn Fn(&crate::platform::MonitorInfo) -> bool| {
            self.order
                .iter()
                .copied()
                .find(|&m| f(&self.monitors[m].info))
        };
        find(&|i| i.uuid == sm.uuid)
            .or_else(|| find(&|i| !sm.name.is_empty() && i.name == sm.name))
            .or_else(|| {
                find(&|i| {
                    (i.frame.w - sm.frame.w).abs() < 1.0 && (i.frame.h - sm.frame.h).abs() < 1.0
                })
            })
            .or_else(|| find(&|i| i.is_main))
            .unwrap_or(self.focused_monitor)
    }

    fn drop_session(&mut self) {
        let Some(old) = self.restore.take() else {
            return;
        };
        for s in old.specs.values() {
            if let Some(l) = s.leaf
                && self.tree.contains(l)
            {
                let root = self.tree.root_of(l);
                self.tree.remove_leaf(l);
                self.tree.normalize(root);
            }
        }
    }

    /// Placeholders for a saved subtree under `parent`, in DFS order.
    fn build(
        &mut self,
        parent: NodeId,
        node: &SavedNode,
        ws: WorkspaceId,
        focus: Option<usize>,
        idx: &mut usize,
        session: &mut RestoreSession,
    ) {
        match node {
            SavedNode::Container {
                layout,
                weight,
                ratio,
                children,
            } => {
                let c = self.tree.push_container(parent, *layout, *weight);
                self.tree.set_ratio(c, *ratio);
                for ch in children {
                    self.build(c, ch, ws, focus, idx, session);
                }
            }
            SavedNode::Window { weight, window } => {
                let id = self.next_spec;
                self.next_spec = self.next_spec.wrapping_add(1);
                let leaf = self.tree.push_leaf(parent, Leaf::Pending(id), *weight);
                session.specs.insert(
                    id,
                    Spec {
                        saved: window.clone(),
                        ws,
                        leaf: Some(leaf),
                        float: None,
                        stays: false,
                        focus: focus == Some(*idx),
                        key: spec_key(window),
                        held: None,
                    },
                );
                *idx += 1;
            }
        }
    }

    /// `false` when nothing was done (another workspace model). `wait`
    /// says what a slot no window took yet waits for (`Await`).
    /// The layout a restored workspace root takes. A plain row of
    /// windows saved as tiles is what every layout looked like before the
    /// master default; with a master layout as the default, such a row
    /// comes back as master and stack, so a desk or profile filed under
    /// the old default converts on its own. Anything nested, or a tiles
    /// default, is restored as saved.
    fn restored_root_layout(&self, saved: Layout, children: &[SavedNode]) -> Layout {
        let default = self.cfg.layout.default;
        let flat = children
            .iter()
            .all(|c| matches!(c, SavedNode::Window { .. }));
        if default.is_master() && saved.is_tiles() && flat {
            default
        } else {
            saved
        }
    }

    /// Drop every placeholder now and end the session: a daemon adopting
    /// a hot-swap manifest knows the layout is milliseconds old, so a
    /// window it does not find is gone, not on its way.
    pub fn forget_pending(&mut self) {
        let now = self.now;
        if let Some(s) = self.restore.as_mut() {
            for d in s.deadlines.values_mut() {
                *d = now;
            }
        }
        self.expire_restore();
    }

    ///
    /// With `out`, windows in native fullscreen are asked onto the
    /// desktop and their slots kept for them (a profile, a desk); without
    /// (a start, where nothing moved) they stay in fullscreen and only
    /// take their saved workspace. With `spread`, windows that match no
    /// slot go to free workspaces of their monitor (`place_spread`)
    /// instead of its visible one.
    pub(super) fn restore_inner(
        &mut self,
        mut saved: SavedState,
        wait: Await,
        out: bool,
        spread: bool,
    ) -> bool {
        if saved.model != self.model_name() {
            tracing::warn!(
                saved = %saved.model,
                running = self.model_name(),
                "saved layout uses another workspace model; not restoring"
            );
            return false;
        }
        self.drop_session();
        // A layout from before named workspaces (each monitor its own
        // 1…9) or one hand-edited: names made unique, empty ones dropped.
        // A `persistent` name is kept, as it always was.
        for w in saved
            .monitors
            .iter_mut()
            .flat_map(|m| m.workspaces.iter_mut())
        {
            w.keep |= self.cfg.workspaces.persistent.contains(&w.name);
        }
        let migrated = tatami_state::named::migrate(&mut saved);
        if !migrated.is_empty() {
            tracing::info!(
                renamed = ?migrated.renamed,
                dropped = migrated.dropped.len(),
                "restore: workspace names made unique"
            );
        }

        // Every tiled window leaves its tree; matched ones get a slot, the
        // rest go back to the workspace they were in when it is one made
        // or named by hand, or to their rule's, else to their monitor's
        // visible workspace.
        let mut loose: Vec<(WindowId, MonitorId, WorkspaceId)> = Vec::new();
        for ws in self.model.all() {
            let mon = self.ws_monitor(ws);
            for id in self.ws_windows(ws) {
                if self.wins[id].leaf.is_some() {
                    loose.push((id, mon, ws));
                }
            }
        }
        for &(id, _, _) in &loose {
            self.detach(id);
        }

        let mut session = RestoreSession::default();
        for sm in &saved.monitors {
            let m = self.map_monitor(sm);
            for sw in &sm.workspaces {
                let Some(ws) = self.create_ws(m, &sw.name) else {
                    continue;
                };
                // Names are unique: the workspace may live on another
                // monitor now (a monitor that left took it along), and the
                // layout says where it belongs.
                if self.ws_monitor(ws) != m {
                    let layout = self.cfg.layout.default;
                    self.model.relocate(
                        ws,
                        m,
                        &mut super::creator(&mut self.tree, &mut self.workspaces, layout),
                    );
                    if let Some(w) = self.workspaces.get_mut(ws) {
                        w.monitor = m;
                    }
                }
                if sw.keep {
                    self.model.set_kept(ws, true);
                }
                let root = self.workspaces[ws].root;
                let mut idx = 0;
                match &sw.root {
                    SavedNode::Container {
                        layout,
                        ratio,
                        children,
                        ..
                    } if self.tree.children(root).is_empty() => {
                        self.tree
                            .set_layout(root, self.restored_root_layout(*layout, children));
                        self.tree.set_ratio(root, *ratio);
                        for c in children {
                            self.build(root, c, ws, sw.focused, &mut idx, &mut session);
                        }
                    }
                    other => self.build(root, other, ws, sw.focused, &mut idx, &mut session),
                }
                self.tree.normalize(root);
                for f in &sw.floating {
                    let id = self.next_spec;
                    self.next_spec = self.next_spec.wrapping_add(1);
                    session.specs.insert(
                        id,
                        Spec {
                            saved: f.window.clone(),
                            ws,
                            leaf: None,
                            float: Some(f.frame),
                            stays: f.stays,
                            focus: false,
                            key: spec_key(&f.window),
                            held: None,
                        },
                    );
                }
            }
        }
        session.total = session.specs.len();

        // Global best-first matching of the windows we already have.
        let mut cands: Vec<WindowId> = loose.iter().map(|l| l.0).collect();
        cands.extend(
            self.wins
                .iter()
                .filter(|(_, m)| m.w.kind == WindowKind::Floating && !m.w.away())
                .map(|(id, _)| id),
        );
        let natives: Vec<WindowId> = self
            .wins
            .iter()
            .filter(|(_, m)| m.w.kind == WindowKind::NativeFullscreen && !m.w.minimized)
            .map(|(id, _)| id)
            .collect();
        cands.extend(&natives);
        let mut pairs: Vec<(u32, u32, usize)> = Vec::new();
        for (ci, &id) in cands.iter().enumerate() {
            let input = match_input(&self.wins[id].w);
            for (&sid, s) in &session.specs {
                if let Some(sc) = score(&s.saved, &input) {
                    pairs.push((sc, sid, ci));
                }
            }
        }
        pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        self.restore = Some(session);
        let mut used = vec![false; cands.len()];
        for (_, sid, ci) in pairs {
            if used[ci]
                || !self
                    .restore
                    .as_ref()
                    .is_some_and(|s| s.specs.contains_key(&sid))
            {
                continue;
            }
            used[ci] = true;
            if self.wins[cands[ci]].w.kind == WindowKind::NativeFullscreen {
                self.hold_spec(cands[ci], sid, out);
            } else {
                self.fill_spec(cands[ci], sid);
            }
        }
        if out {
            for id in natives {
                self.leave_fullscreen(id);
            }
        }
        let mut unplaced: Vec<(MonitorId, Vec<WindowId>)> = Vec::new();
        for (ci, &(id, mon, own)) in loose.iter().enumerate() {
            if used[ci] {
                continue;
            }
            // What a workspace made or named by hand held stays there; a
            // window a rule names a workspace for goes to it.
            let home = Some(own)
                .filter(|&w| self.workspaces.contains_key(w) && self.model.is_kept(w))
                .or_else(|| self.rule_workspace(id));
            if let Some(ws) = home {
                self.attach(id, ws, false);
                continue;
            }
            if spread {
                match unplaced.iter_mut().find(|u| u.0 == mon) {
                    Some(u) => u.1.push(id),
                    None => unplaced.push((mon, vec![id])),
                }
                continue;
            }
            if let Some(ws) = self
                .visible_ws(mon)
                .or_else(|| self.visible_ws(self.focused_monitor))
            {
                self.attach(id, ws, false);
            }
        }
        for (m, ids) in unplaced {
            let m = if self.monitors.contains_key(m) {
                m
            } else {
                self.focused_monitor
            };
            self.place_spread(m, ids);
        }

        for sm in &saved.monitors {
            let m = self.map_monitor(sm);
            if let Some(ws) = self.model.find(&sm.active) {
                // Visibility only; `relayout_all` below parks and shows.
                let _ = self.model.switch(m, ws);
            }
        }
        if let Some(u) = &saved.focused_monitor
            && let Some(&m) = self
                .order
                .iter()
                .find(|&&m| &self.monitors[m].info.uuid == u)
        {
            self.focused_monitor = m;
        }

        if wait == Await::Launch {
            self.launch_missing();
        }
        let later = self.now + Duration::from_secs(self.cfg.restore.timeout_s);
        let running: HashSet<String> = self
            .apps
            .values()
            .flat_map(|a| [a.info.bundle_id.clone(), Some(a.info.name.clone())])
            .flatten()
            .collect();
        if let Some(s) = self.restore.as_mut() {
            for sp in s.specs.values().filter(|sp| sp.held.is_none()) {
                let deadline = match wait {
                    Await::Launch => later,
                    Await::Running if running.contains(&sp.key) => later,
                    Await::Running | Await::Nothing => self.now,
                };
                s.deadlines.insert(sp.key.clone(), deadline);
            }
        }

        self.relayout_all();
        if let Some(ws) = self.visible_ws(self.focused_monitor) {
            self.focus_ws(ws);
        }
        self.gc();
        self.emit_restore();
        self.dirty = true;
        true
    }

    /// Launch apps with unmatched specs: once per bundle id, only when not
    /// running, never for `restore.ignore`.
    fn launch_missing(&mut self) {
        if !self.cfg.restore.launch_apps {
            return;
        }
        let Some(s) = self.restore.as_mut() else {
            return;
        };
        let mut want: Vec<String> = Vec::new();
        for sp in s.specs.values() {
            if let Some(b) = &sp.saved.bundle_id
                && !want.contains(b)
                && !s.launched.contains(b)
                && !self.cfg.restore.ignore.contains(b)
                && !self
                    .apps
                    .values()
                    .any(|a| a.info.bundle_id.as_deref() == Some(b.as_str()))
            {
                want.push(b.clone());
            }
        }
        for b in want {
            // Always on the record: an app the user did not start must
            // be traceable to the restore that started it.
            tracing::info!(bundle = %b, "restore: launching");
            if let Err(e) = self.p.launch(&b) {
                tracing::warn!(bundle = %b, "restore: launch failed: {e}");
            }
            s.launched.insert(b);
        }
    }

    /// A window in native fullscreen matched a spec: it takes the spec's
    /// workspace now. With `keep` the slot waits for it to reach the
    /// desktop; without, the window is staying where it is and the slot
    /// goes.
    fn hold_spec(&mut self, id: WindowId, sid: u32, keep: bool) {
        let Some(s) = self.restore.as_mut() else {
            return;
        };
        let Some(spec) = s.specs.get_mut(&sid) else {
            return;
        };
        let (ws, leaf) = (spec.ws, spec.leaf);
        if keep {
            spec.held = Some(id);
        } else {
            s.specs.remove(&sid);
            if let Some(l) = leaf
                && self.tree.contains(l)
            {
                let root = self.tree.root_of(l);
                self.tree.remove_leaf(l);
                self.tree.normalize(root);
            }
        }
        let from = std::mem::replace(&mut self.wins[id].ws, ws);
        if from != ws
            && let Some(w) = self.workspaces.get_mut(from)
            && w.native == Some(id)
        {
            w.native = None;
        }
    }

    /// The slot kept for `id` is given up: the window is gone, or will
    /// not leave fullscreen.
    pub(super) fn drop_held(&mut self, id: WindowId) {
        let Some(s) = self.restore.as_mut() else {
            return;
        };
        let ids: Vec<u32> = s
            .specs
            .iter()
            .filter(|(_, sp)| sp.held == Some(id))
            .map(|(&i, _)| i)
            .collect();
        let mut touched: Vec<WorkspaceId> = Vec::new();
        for i in ids {
            let Some(sp) = s.specs.remove(&i) else {
                continue;
            };
            if let Some(l) = sp.leaf
                && self.tree.contains(l)
            {
                let root = self.tree.root_of(l);
                self.tree.remove_leaf(l);
                self.tree.normalize(root);
            }
            touched.push(sp.ws);
        }
        if touched.is_empty() {
            return;
        }
        for ws in touched {
            self.relayout(ws);
        }
        self.emit_restore();
        self.dirty = true;
    }

    /// Put a window into a spec's slot (tiled placeholder or floating frame).
    /// Does not lay out.
    fn fill_spec(&mut self, id: WindowId, sid: u32) {
        let Some(mut spec) = self.restore.as_mut().and_then(|s| s.specs.remove(&sid)) else {
            return;
        };
        self.detach(id);
        let ws = spec.ws;
        if !self.workspaces.contains_key(ws) {
            return;
        }
        // A window that floats by rule (or cannot be resized) stays floating
        // even if it was saved in a tiled slot: the slot is dropped and the
        // window keeps its frame in the saved workspace.
        if self.wins[id].w.kind == WindowKind::Floating {
            if let Some(leaf) = spec.leaf.take()
                && self.tree.pending_of(leaf) == Some(sid)
            {
                self.tree.remove_leaf(leaf);
                let root = self.workspaces[ws].root;
                self.tree.normalize(root);
            }
            spec.float = spec.float.or(Some(self.wins[id].w.frame));
        }
        self.wins[id].ws = ws;
        match spec.leaf {
            Some(leaf) if self.tree.pending_of(leaf) == Some(sid) => {
                self.tree.replace_pending(leaf, id);
                let m = &mut self.wins[id];
                m.w.kind = WindowKind::Tiled;
                m.leaf = Some(leaf);
                let w = &mut self.workspaces[ws];
                if spec.focus || w.focused.is_none() {
                    w.focused = Some(leaf);
                    if spec.focus {
                        self.tree.note_focus(leaf);
                    }
                }
                if !self.model.is_visible(ws) {
                    self.park(id);
                }
            }
            Some(_) => {
                self.wins[id].w.kind = WindowKind::Tiled;
                self.attach(id, ws, false);
            }
            // Saved floating, but a tile now, from a file that does not
            // say the float was settled: tiled. Layouts saved before 1.0
            // recorded windows floated on a launch-time answer, and
            // honouring them re-floated a whole desk.
            None if self.wins[id].w.kind != WindowKind::Floating && !spec.stays => {
                self.wins[id].w.kind = WindowKind::Tiled;
                self.attach(id, ws, false);
            }
            None => {
                // Saved floating as its settled kind: it floats again,
                // whatever the window says of itself today. A hot swap or
                // a restart must not change what a window is (Tailscale,
                // 2026-12-13: floating on its word for a day, tiled by the
                // swap onto a monitor it could not fill).
                let m = &mut self.wins[id];
                if m.w.kind != WindowKind::Floating {
                    tracing::info!(app = %m.w.app_label(), window = ?m.w.handle, "restore: floating again, as it was saved");
                    m.w.kind = WindowKind::Floating;
                }
                if spec.stays {
                    // Its float is settled; no recheck tiles it.
                    m.shape_until = None;
                }
                let area = self
                    .monitors
                    .get(self.ws_monitor(ws))
                    .map(|m| m.info.visible)
                    .unwrap_or_default();
                let r = fit_into(spec.float.unwrap_or(self.wins[id].w.frame), &area);
                if self.model.is_visible(ws) {
                    self.request_frame(id, r);
                } else {
                    self.wins[id].float_frame = Some(r);
                }
                self.attach(id, ws, false);
            }
        }
        let timeout = Duration::from_secs(self.cfg.restore.timeout_s);
        let now = self.now;
        if let Some(s) = self.restore.as_mut() {
            if s.specs.values().any(|sp| sp.key == spec.key) {
                if let Some(d) = s.deadlines.get_mut(&spec.key) {
                    *d = now + timeout;
                }
            } else {
                s.deadlines.remove(&spec.key);
            }
        }
        self.dirty = true;
    }

    /// A fresh window during a session: take a matching slot if any.
    pub(super) fn try_restore_slot(&mut self, id: WindowId) -> bool {
        let Some(s) = &self.restore else {
            return false;
        };
        let held = s
            .specs
            .iter()
            .find(|(_, sp)| sp.held == Some(id))
            .map(|(&i, _)| i);
        let Some(sid) = held.or_else(|| s.best(&match_input(&self.wins[id].w))) else {
            return false;
        };
        self.fill_spec(id, sid);
        let h = self.wins[id].w.handle;
        if self.pending_focus.take_if(|p| *p == h).is_some() {
            self.note_focused(id);
        }
        let ws = self.wins[id].ws;
        self.relayout(ws);
        self.emit_restore();
        true
    }

    /// Prune the placeholders of apps whose deadline passed.
    pub(super) fn expire_restore(&mut self) {
        // Without Accessibility nothing has been seen yet; the clock
        // starts when trust arrives (`TrustChanged`), not before.
        if !self.trusted {
            return;
        }
        let now = self.now;
        let Some(s) = self.restore.as_mut() else {
            return;
        };
        let expired: Vec<String> = s
            .deadlines
            .iter()
            .filter(|(_, d)| **d <= now)
            .map(|(k, _)| k.clone())
            .collect();
        if expired.is_empty() {
            return;
        }
        let mut touched: Vec<WorkspaceId> = Vec::new();
        for k in expired {
            tracing::info!(app = %k, "restore: gave up waiting for windows");
            s.deadlines.remove(&k);
            let ids: Vec<u32> = s
                .specs
                .iter()
                .filter(|(_, sp)| sp.key == k && sp.held.is_none())
                .map(|(&i, _)| i)
                .collect();
            for i in ids {
                let Some(sp) = s.specs.remove(&i) else {
                    continue;
                };
                if let Some(l) = sp.leaf
                    && self.tree.contains(l)
                {
                    let root = self.tree.root_of(l);
                    self.tree.remove_leaf(l);
                    self.tree.normalize(root);
                }
                if !touched.contains(&sp.ws) {
                    touched.push(sp.ws);
                }
            }
        }
        for ws in touched {
            self.relayout(ws);
        }
        self.emit_restore();
        self.gc();
        self.dirty = true;
    }

    /// Broadcast progress; end the session when nothing is pending.
    fn emit_restore(&mut self) {
        let Some(s) = &self.restore else {
            return;
        };
        let (pending, total) = (s.pending(), s.total);
        self.emit(IpcEvent::Restore { pending, total });
        self.status_dirty = true;
        if pending == 0 {
            // A desk's restore is over: its layout asserted once more,
            // the apps having had their time.
            if self.restore.take().is_some_and(|s| s.desk) {
                tracing::info!("desk restored: every slot filled or given up");
                self.reassert_at = Some(self.now + super::REASSERT_AFTER);
            }
        }
    }
}
