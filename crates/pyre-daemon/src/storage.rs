// redb-backed daemon storage.
//
// Phase 3 scope: layout persistence keyed by session name. Future phases add
// scrollback rings, command history, and the AI vector store.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use pyre_protocol::{LayoutSnapshot, PaneId};
use redb::{Database, ReadableTable, TableDefinition};

const LAYOUTS: TableDefinition<&str, &[u8]> = TableDefinition::new("layouts");
const REPLAYS: TableDefinition<&str, &[u8]> = TableDefinition::new("replays");

pub struct Storage {
    db: Database,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create_dir_all {parent:?}"))?;
        }
        let db = Database::create(&path)
            .with_context(|| format!("open redb at {:?}", path.as_ref()))?;
        // Eagerly create tables so reads never see "table not found".
        {
            let txn = db.begin_write()?;
            txn.open_table(LAYOUTS)?;
            txn.open_table(REPLAYS)?;
            txn.commit()?;
        }
        Ok(Self { db })
    }

    pub fn save_layout(&self, name: &str, layout: &LayoutSnapshot) -> Result<()> {
        let bytes = postcard::to_allocvec(layout)?;
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(LAYOUTS)?;
            table.insert(name, bytes.as_slice())?;
        }
        txn.commit()?;
        Ok(())
    }

    pub fn load_layout(&self, name: &str) -> Result<Option<LayoutSnapshot>> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(LAYOUTS)?;
        let Some(v) = table.get(name)? else {
            return Ok(None);
        };
        let snap: LayoutSnapshot = postcard::from_bytes(v.value())?;
        Ok(Some(snap))
    }

    pub fn list_session_names(&self) -> Result<Vec<String>> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(LAYOUTS)?;
        let mut out = Vec::new();
        for entry in table.iter()? {
            let (k, _) = entry?;
            out.push(k.value().to_string());
        }
        out.sort();
        Ok(out)
    }

    /// Move a session's persisted layout + replays from `old` to `new` in a
    /// single transaction. Returns `Ok(false)` if `old` has no persisted state
    /// (the in-memory session may still exist; that's the caller's problem).
    pub fn rename_session(&self, old: &str, new: &str) -> Result<bool> {
        let txn = self.db.begin_write()?;
        let moved = {
            let mut layouts = txn.open_table(LAYOUTS)?;
            let layout = layouts.get(old)?.map(|v| v.value().to_vec());
            let mut replays = txn.open_table(REPLAYS)?;
            let replay = replays.get(old)?.map(|v| v.value().to_vec());
            match (layout, replay) {
                (None, None) => false,
                (layout, replay) => {
                    if let Some(l) = layout {
                        layouts.insert(new, l.as_slice())?;
                        layouts.remove(old)?;
                    }
                    if let Some(r) = replay {
                        replays.insert(new, r.as_slice())?;
                        replays.remove(old)?;
                    }
                    true
                }
            }
        };
        txn.commit()?;
        Ok(moved)
    }

    /// Wipe every session entry on disk. Used by the GUI's
    /// "clear all sessions" chord — pairs with `Mux::clear_all` which
    /// kills the running shells in memory.
    pub fn clear_all_sessions(&self) -> Result<()> {
        let txn = self.db.begin_write()?;
        {
            // Re-creating the table erases everything in it.
            txn.delete_table(LAYOUTS)?;
            txn.delete_table(REPLAYS)?;
            txn.open_table(LAYOUTS)?;
            txn.open_table(REPLAYS)?;
        }
        txn.commit()?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn delete_session(&self, name: &str) -> Result<()> {
        let txn = self.db.begin_write()?;
        {
            let mut layouts = txn.open_table(LAYOUTS)?;
            layouts.remove(name)?;
            let mut replays = txn.open_table(REPLAYS)?;
            replays.remove(name)?;
        }
        txn.commit()?;
        Ok(())
    }

    /// Persist a session's pane replay buffers in one shot — `(pane_id, bytes)`
    /// tuples encoded as postcard.
    pub fn save_replays(&self, name: &str, replays: &[(PaneId, Vec<u8>)]) -> Result<()> {
        let bytes = postcard::to_allocvec(replays)?;
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(REPLAYS)?;
            table.insert(name, bytes.as_slice())?;
        }
        txn.commit()?;
        Ok(())
    }

    /// Drop the persisted replay buffers for a session without touching its
    /// layout. Currently unused — kept for a manual "wipe replay
    /// only" surface (e.g., a future palette command). The daemon's
    /// `recreate_from_saved` now preserves saved replays to restore
    /// scrollback on restart instead of dropping them.
    #[allow(dead_code)]
    pub fn clear_replays(&self, name: &str) -> Result<()> {
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(REPLAYS)?;
            table.remove(name)?;
        }
        txn.commit()?;
        Ok(())
    }

    #[allow(dead_code)] // retained for parity with save_replays; will return when daemon-restart replays are wired back in
    pub fn load_replays(&self, name: &str) -> Result<std::collections::HashMap<PaneId, Vec<u8>>> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(REPLAYS)?;
        let Some(v) = table.get(name)? else {
            return Ok(std::collections::HashMap::new());
        };
        let list: Vec<(PaneId, Vec<u8>)> = postcard::from_bytes(v.value())?;
        Ok(list.into_iter().collect())
    }
}

/// Default state-file path. PYRE_STATE_DIR overrides; otherwise prefers
/// $XDG_DATA_HOME/pyre, then $HOME/.pyre, then /tmp.
#[cfg(test)]
mod tests {
    use super::*;
    use pyre_protocol::TreeNode;

    fn snapshot(rows: u16, cols: u16) -> LayoutSnapshot {
        LayoutSnapshot {
            tree: TreeNode::Leaf(PaneId(0)),
            focused: PaneId(0),
            rows,
            cols,
            pane_names: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn rename_moves_layout_and_replays() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        s.save_layout("alpha", &snapshot(10, 80)).unwrap();
        s.save_replays("alpha", &[(PaneId(0), b"hello".to_vec())])
            .unwrap();

        assert!(s.rename_session("alpha", "beta").unwrap());

        assert!(s.load_layout("alpha").unwrap().is_none());
        assert!(s.load_layout("beta").unwrap().is_some());
        assert_eq!(
            s.load_replays("beta").unwrap().get(&PaneId(0)),
            Some(&b"hello".to_vec())
        );
        assert!(s.load_replays("alpha").unwrap().is_empty());
    }

    #[test]
    fn rename_missing_returns_false() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        assert!(!s.rename_session("ghost", "phantom").unwrap());
    }
}

pub fn default_path() -> PathBuf {
    if let Ok(dir) = std::env::var("PYRE_STATE_DIR") {
        return PathBuf::from(dir).join("state.redb");
    }
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("pyre").join("state.redb");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".pyre").join("state.redb");
    }
    PathBuf::from("/tmp").join(format!(
        "pyre-{}-state.redb",
        std::env::var("USER").unwrap_or_else(|_| "anon".into())
    ))
}
