//! The workspace list (`<leader> w l`, 8.14) and the server's note of
//! which workspace each session has in front.
//!
//! The list is the editor's [`Picker`] titled `workspaces`, its rows read
//! from `editor/workspaces` each time it opens (rows are server-wide: a
//! session may have saved or deleted one a second ago), never cached.
//! Outside a debug set: every saved workspace by name, a debug set app's
//! row (`<set>/<app>`) left out - it is only valid inside its set. Inside
//! a set: the set's apps first, numbered as `<leader> w N` numbers them,
//! with their state words, then the other workspaces dimmed.
//!
//! `Enter` switches through the functions the keys use, never
//! `workspace_load` directly: a set's app through `debug_set_switch`
//! (`<leader> w N` in a set), any other row through
//! `workspace_switch_to` (`<leader> w N` outside one), so the refusals
//! are the keys' own.
//!
//! **`(session N)`.** [`OpenWorkspaces`] is one per server (kludge-core's
//! `Services`): session id -> the workspace that session's editor has in
//! front, published from `Tab::poll` when it changes and removed by the
//! server when the session ends (normally, with an error or a panic).
//! Information only: switching to a workspace open elsewhere is allowed,
//! as `:wload` always allowed it - file text is shared (`SharedDocs`), so
//! nothing is lost. No I/O under its lock.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use super::*;

/// Which workspace each live session of this server has in front, by
/// session id. Shared by every session's editor; per-view state (the
/// picker, its query) stays on the tab.
#[derive(Debug, Default)]
pub struct OpenWorkspaces {
    map: Mutex<HashMap<u32, String>>,
}

impl OpenWorkspaces {
    /// Session `session` now has `name` in front (`None`: no workspace).
    pub fn set(&self, session: u32, name: Option<&str>) {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match name {
            Some(n) => {
                map.insert(session, n.to_string());
            }
            None => {
                map.remove(&session);
            }
        }
    }

    /// Session `session` ended: forget it.
    pub fn remove(&self, session: u32) {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&session);
    }

    /// Every workspace another session has in front: name -> the session
    /// ids, ascending. `me` (this session) is left out.
    pub fn others(&self, me: Option<u32>) -> BTreeMap<String, Vec<u32>> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut out: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for (id, name) in map {
            if Some(id) != me {
                out.entry(name).or_default().push(id);
            }
        }
        for ids in out.values_mut() {
            ids.sort_unstable();
        }
        out
    }

    /// The workspace session `session` has in front, if any.
    pub fn of(&self, session: u32) -> Option<String> {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&session)
            .cloned()
    }
}

/// The picker row's tag for a workspace (`PickItem::path`).
const TAG_WS: &str = "workspace:";
/// The tag for an app of the open debug set (by its name).
const TAG_APP: &str = "workspace-app:";

/// Is `name` a debug set app's row (`<set>/<app>` for a remembered set)?
pub(crate) fn is_set_row(name: &str, sets: &[String]) -> bool {
    name.split_once('/')
        .is_some_and(|(set, app)| !app.is_empty() && sets.iter().any(|s| s == set))
}

/// `(session 4)` / `(sessions 4, 7)`.
fn sessions_note(ids: &[u32]) -> Option<String> {
    match ids {
        [] => None,
        [one] => Some(format!("(session {one})")),
        many => Some(format!(
            "(sessions {})",
            many.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

impl EditorTab {
    /// Hand the editor the server's [`OpenWorkspaces`].
    pub fn set_open_workspaces(&mut self, reg: Arc<OpenWorkspaces>) {
        self.open_ws = Some(reg);
        self.ws_published = None;
    }

    /// From `poll`: publish the workspace in front when it changed (one
    /// comparison when nothing moved).
    pub(crate) fn publish_workspace(&mut self) {
        let (Some(reg), Some(id)) = (self.open_ws.as_ref(), self.ctx.session_id()) else {
            return;
        };
        let now = self.current_workspace.clone();
        if self.ws_published.as_ref() == Some(&now) {
            return;
        }
        reg.set(id, now.as_deref());
        self.ws_published = Some(now);
    }

    /// The saved workspaces `<leader> w n / p / N` and the list go
    /// through, sorted by name: a debug set app's row (`<set>/<app>`) is
    /// left out - it belongs to its set.
    pub(crate) fn listed_workspace_names(&self) -> Option<Vec<String>> {
        let kv = self.ws_kv()?;
        let sets = debug_set::set_names(kv);
        let mut names: Vec<String> = kv
            .iter_keys(WORKSPACES_TREE, 0, usize::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(|k| String::from_utf8_lossy(&k).into_owned())
            .filter(|n| !is_set_row(n, &sets))
            .collect();
        names.sort();
        Some(names)
    }

    /// `<leader> w N` outside a set, and the list's `Enter` on a
    /// workspace: refused while a buffer is dirty, else loaded. Inside a
    /// set the load's own rule decides (a set app is switched to, any
    /// other workspace refused).
    pub(crate) fn workspace_switch_to(&mut self, name: &str) {
        if self.debug_set.is_none() && self.buffers.iter().any(|b| b.dirty) {
            self.set_status(
                "buffers are dirty - :w or :bd! before switching workspaces".into(),
                StatusKind::Error,
            );
            return;
        }
        self.workspace_load(name);
    }

    /// The buffer count of saved workspace `name`, as the row's detail.
    fn ws_buffers_word(kv: &dyn KvStore, name: &str) -> String {
        match kv.get(WORKSPACES_TREE, name.as_bytes()) {
            Ok(Some(bytes)) => match serde_json::from_slice::<WorkspaceData>(&bytes) {
                Ok(d) if d.buffers.len() == 1 => "1 buffer".into(),
                Ok(d) => format!("{} buffers", d.buffers.len()),
                Err(_) => "unreadable".into(),
            },
            Ok(None) => "new".into(),
            Err(_) => "unreadable".into(),
        }
    }

    /// The list's rows, read from the store now, and the dimmed ones.
    pub(crate) fn workspace_list_items(&self) -> Option<(Vec<PickItem>, Vec<usize>)> {
        let kv = self.ws_kv()?;
        let names = self.listed_workspace_names()?;
        let others = self
            .open_ws
            .as_ref()
            .map(|r| r.others(self.ctx.session_id()))
            .unwrap_or_default();
        let current = self.current_workspace.as_deref();
        let detail = |name: &str, extra: Option<&str>| -> String {
            let mut parts = Vec::new();
            if let Some(e) = extra {
                parts.push(e.to_string());
            }
            parts.push(Self::ws_buffers_word(kv, name));
            if current == Some(name) {
                parts.push("(current)".into());
            }
            if let Some(n) = others.get(name).and_then(|ids| sessions_note(ids)) {
                parts.push(n);
            }
            parts.join("  ")
        };
        let item = |label: String, detail: String, tag: String| PickItem {
            label,
            detail,
            path: PathBuf::from(tag),
            line: 0,
            col: 0,
        };
        let mut items = Vec::new();
        let mut dimmed = Vec::new();
        if let Some(set) = self.debug_set.as_ref() {
            for (i, app) in set.apps.iter().enumerate() {
                let state = if i == set.front {
                    &self.dap_state
                } else {
                    &app.slot.state
                };
                let ws = debug_set::workspace_name(&set.name, &app.cfg.app);
                items.push(item(
                    format!("{} {} [{}]", i + 1, app.cfg.app, app.word(state)),
                    detail(&ws, None),
                    format!("{TAG_APP}{}", app.cfg.app),
                ));
            }
            for name in &names {
                dimmed.push(items.len());
                items.push(item(
                    name.clone(),
                    detail(name, None),
                    format!("{TAG_WS}{name}"),
                ));
            }
        } else {
            for name in &names {
                items.push(item(
                    name.clone(),
                    detail(name, None),
                    format!("{TAG_WS}{name}"),
                ));
            }
        }
        Some((items, dimmed))
    }

    /// `<leader> w l`: the list, read from the store now.
    pub(crate) fn open_workspace_list(&mut self) {
        let Some((items, dimmed)) = self.workspace_list_items() else {
            self.set_status("workspaces: store unavailable".into(), StatusKind::Error);
            return;
        };
        if items.is_empty() {
            self.set_status("no workspaces saved".into(), StatusKind::Info);
            return;
        }
        // The current row selected, so `Enter` at once changes nothing
        // by surprise and `Down` is the next one.
        let at = items.iter().position(|it| it.detail.contains("(current)"));
        let mut picker = Picker::new("workspaces", items)
            .with_verb("switch")
            .with_dimmed(dimmed);
        if let Some(at) = at {
            picker.selected = at;
        }
        self.picker = Some(picker);
        self.ws_list_open = true;
    }

    /// `Enter` on a row of the list: the keys' own switch.
    pub(crate) fn workspace_list_pick(&mut self, it: &PickItem) {
        let tag = it.path.to_string_lossy().into_owned();
        if let Some(app) = tag.strip_prefix(TAG_APP) {
            let at = self
                .debug_set
                .as_ref()
                .and_then(|s| s.apps.iter().position(|a| a.cfg.app == app));
            match at {
                Some(i) => {
                    self.debug_set_switch(i);
                }
                None => self.set_status(
                    format!("no app {app} in the open debug set - <leader> w l lists again"),
                    StatusKind::Error,
                ),
            }
        } else if let Some(name) = tag.strip_prefix(TAG_WS) {
            self.workspace_switch_to(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_keeps_one_row_per_session() {
        let r = OpenWorkspaces::default();
        r.set(4, Some("alpha"));
        r.set(7, Some("alpha"));
        r.set(9, Some("beta"));
        let o = r.others(Some(9));
        assert_eq!(o.get("alpha"), Some(&vec![4, 7]));
        assert_eq!(o.get("beta"), None, "this session is left out");
        r.set(4, None);
        r.remove(7);
        assert!(r.others(Some(9)).get("alpha").is_none());
        assert_eq!(r.of(9).as_deref(), Some("beta"));
    }

    #[test]
    fn a_poisoned_registry_still_answers() {
        let r = Arc::new(OpenWorkspaces::default());
        r.set(1, Some("x"));
        let r2 = r.clone();
        let _ = std::thread::spawn(move || {
            let _g = r2.map.lock().unwrap();
            panic!("poison it");
        })
        .join();
        r.remove(1);
        r.set(2, Some("y"));
        assert_eq!(r.of(2).as_deref(), Some("y"));
    }

    #[test]
    fn set_rows_are_known_by_their_set() {
        let sets = vec!["demo".to_string()];
        assert!(is_set_row("demo/api", &sets));
        assert!(!is_set_row("demo/", &sets));
        assert!(!is_set_row("other/api", &sets));
        assert!(!is_set_row(".proj/Users/x/repo", &sets));
        assert!(!is_set_row("alpha", &sets));
    }

    #[test]
    fn sessions_are_noted() {
        assert_eq!(sessions_note(&[]), None);
        assert_eq!(sessions_note(&[3]).as_deref(), Some("(session 3)"));
        assert_eq!(sessions_note(&[3, 8]).as_deref(), Some("(sessions 3, 8)"));
    }
}
