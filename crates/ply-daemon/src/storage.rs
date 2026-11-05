// redb-backed daemon storage.
//
// Phase 3 scope: layout persistence keyed by session name. Future phases add
// scrollback rings, command history, and the AI vector store.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ply_protocol::{LayoutSnapshot, PaneId};
use redb::{Database, ReadableTable, TableDefinition};

const LAYOUTS: TableDefinition<&str, &[u8]> = TableDefinition::new("layouts");
const REPLAYS: TableDefinition<&str, &[u8]> = TableDefinition::new("replays");

/// Prefix on every `ReplaySnapshot` blob. The trailing byte is the format
/// version — bump it and old blobs are ignored rather than misread.
const REPLAY_MAGIC: &[u8] = b"PLYRPL\x01";

pub struct Storage {
    db: Database,
}

/// `LayoutSnapshot` as written by v1.0.0 and earlier (no `cwds`).
/// postcard is not self-describing, so a trailing field added later
/// can't be defaulted on read — we try the current shape first and fall
/// back to this one so an upgrade keeps everyone's layouts.
#[derive(serde::Deserialize)]
struct LayoutSnapshotV1 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    #[serde(default)]
    pane_names: std::collections::HashMap<PaneId, String>,
}

/// Shape written between the cwd change and the window layer.
#[derive(serde::Deserialize)]
struct LayoutSnapshotV3 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    pane_names: std::collections::HashMap<PaneId, String>,
    cwds: std::collections::HashMap<PaneId, String>,
}

/// Layout shape before it recorded its protocol (15): today's windows,
/// no `protocol` field.
#[derive(serde::Deserialize)]
struct LayoutSnapshotV15 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    pane_names: std::collections::HashMap<PaneId, String>,
    cwds: std::collections::HashMap<PaneId, String>,
    windows: Vec<ply_protocol::WindowSnapshot>,
    active: usize,
}

/// Window shape before dwm's nmaster (protocol 14).
#[derive(serde::Deserialize)]
struct WindowSnapshotV14 {
    name: String,
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    zoomed: Option<PaneId>,
    sync: bool,
    floating: Vec<ply_protocol::FloatSnapshot>,
    floating_visible: bool,
    master: bool,
}

#[derive(serde::Deserialize)]
struct LayoutSnapshotV14 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    pane_names: std::collections::HashMap<PaneId, String>,
    cwds: std::collections::HashMap<PaneId, String>,
    windows: Vec<WindowSnapshotV14>,
    active: usize,
}

/// Window shape before the master layout (protocol 6–13).
#[derive(serde::Deserialize)]
struct WindowSnapshotV6 {
    name: String,
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    zoomed: Option<PaneId>,
    sync: bool,
    floating: Vec<ply_protocol::FloatSnapshot>,
    floating_visible: bool,
}

#[derive(serde::Deserialize)]
struct LayoutSnapshotV6 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    pane_names: std::collections::HashMap<PaneId, String>,
    cwds: std::collections::HashMap<PaneId, String>,
    windows: Vec<WindowSnapshotV6>,
    active: usize,
}

/// Window shape before floating panes.
#[derive(serde::Deserialize)]
struct WindowSnapshotV5 {
    name: String,
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    zoomed: Option<PaneId>,
    sync: bool,
}

#[derive(serde::Deserialize)]
struct LayoutSnapshotV5 {
    tree: ply_protocol::TreeNode,
    focused: PaneId,
    cols: u16,
    rows: u16,
    pane_names: std::collections::HashMap<PaneId, String>,
    cwds: std::collections::HashMap<PaneId, String>,
    windows: Vec<WindowSnapshotV5>,
    active: usize,
}

/// What each pane's screen looked like, keyed by the pane ids of the
/// layout snapshot written in the same pass. The bytes are
/// `Term::dump_scrollback` output: feed them to a fresh `Term` and the
/// scrollback and last screen come back.
///
/// Stored in its own table rather than inside `LayoutSnapshot` because the
/// two have very different write rates — the layout is small and flushed
/// every 5s, this is orders of magnitude bigger and flushed rarely.
///
/// On disk it carries `REPLAY_MAGIC`. Earlier versions of ply used this
/// same table for a raw 64 KiB output ring, and postcard is not
/// self-describing: one of those blobs deserializes into this shape
/// *cleanly*, whole buffer consumed, as a single pane holding 64 KiB of
/// unparsed PTY bytes. Feeding that to a restored pane is precisely the
/// mid-escape-sequence garbage the dump-on-attach design exists to
/// prevent, and the length check that guards `decode_layout` doesn't catch
/// it — so the bytes have to say what they are.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ReplaySnapshot {
    pub panes: std::collections::HashMap<PaneId, Vec<u8>>,
}

fn decode_layout(bytes: &[u8]) -> Result<LayoutSnapshot> {
    // postcard's `from_bytes` ignores trailing bytes, so an older blob can
    // decode "successfully" as a newer shape with garbage in the added
    // fields — use `take_from_bytes` and insist the whole buffer was
    // consumed, falling back one shape at a time.
    if let Ok((snap, rest)) = postcard::take_from_bytes::<LayoutSnapshot>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(snap));
    }
    if let Ok((v15, rest)) = postcard::take_from_bytes::<LayoutSnapshotV15>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(LayoutSnapshot {
            tree: v15.tree,
            focused: v15.focused,
            cols: v15.cols,
            rows: v15.rows,
            pane_names: v15.pane_names,
            cwds: v15.cwds,
            windows: v15.windows,
            active: v15.active,
            protocol: 15,
        }));
    }
    if let Ok((v14, rest)) = postcard::take_from_bytes::<LayoutSnapshotV14>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(LayoutSnapshot {
            tree: v14.tree,
            focused: v14.focused,
            cols: v14.cols,
            rows: v14.rows,
            pane_names: v14.pane_names,
            cwds: v14.cwds,
            windows: v14
                .windows
                .into_iter()
                .map(|w| ply_protocol::WindowSnapshot {
                    name: w.name,
                    tree: w.tree,
                    focused: w.focused,
                    zoomed: w.zoomed,
                    sync: w.sync,
                    floating: w.floating,
                    floating_visible: w.floating_visible,
                    master: w.master,
                    masters: 1,
                })
                .collect(),
            active: v14.active,
            protocol: 14,
        }));
    }
    if let Ok((v6, rest)) = postcard::take_from_bytes::<LayoutSnapshotV6>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(LayoutSnapshot {
            tree: v6.tree,
            focused: v6.focused,
            cols: v6.cols,
            rows: v6.rows,
            pane_names: v6.pane_names,
            cwds: v6.cwds,
            windows: v6
                .windows
                .into_iter()
                .map(|w| ply_protocol::WindowSnapshot {
                    name: w.name,
                    tree: w.tree,
                    focused: w.focused,
                    zoomed: w.zoomed,
                    sync: w.sync,
                    floating: w.floating,
                    floating_visible: w.floating_visible,
                    master: false,
                    masters: 1,
                })
                .collect(),
            active: v6.active,
            protocol: 6,
        }));
    }
    if let Ok((v5, rest)) = postcard::take_from_bytes::<LayoutSnapshotV5>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(LayoutSnapshot {
            tree: v5.tree,
            focused: v5.focused,
            cols: v5.cols,
            rows: v5.rows,
            pane_names: v5.pane_names,
            cwds: v5.cwds,
            windows: v5
                .windows
                .into_iter()
                .map(|w| ply_protocol::WindowSnapshot {
                    name: w.name,
                    tree: w.tree,
                    focused: w.focused,
                    zoomed: w.zoomed,
                    sync: w.sync,
                    floating: Vec::new(),
                    floating_visible: false,
                    master: false,
                    masters: 1,
                })
                .collect(),
            active: v5.active,
            protocol: 5,
        }));
    }
    if let Ok((v3, rest)) = postcard::take_from_bytes::<LayoutSnapshotV3>(bytes)
        && rest.is_empty()
    {
        return Ok(with_windows(LayoutSnapshot {
            tree: v3.tree,
            focused: v3.focused,
            cols: v3.cols,
            rows: v3.rows,
            pane_names: v3.pane_names,
            cwds: v3.cwds,
            windows: Vec::new(),
            active: 0,
            protocol: 3,
        }));
    }
    let (v1, _) = postcard::take_from_bytes::<LayoutSnapshotV1>(bytes)
        .context("decode layout snapshot (v1 fallback)")?;
    Ok(with_windows(LayoutSnapshot {
        tree: v1.tree,
        focused: v1.focused,
        cols: v1.cols,
        rows: v1.rows,
        pane_names: v1.pane_names,
        cwds: Default::default(),
        windows: Vec::new(),
        active: 0,
        protocol: 1,
    }))
}

/// A snapshot without a window list is a single-window session.
fn with_windows(mut snap: LayoutSnapshot) -> LayoutSnapshot {
    if snap.windows.is_empty() {
        snap.windows.push(ply_protocol::WindowSnapshot {
            name: "1".into(),
            tree: snap.tree.clone(),
            focused: snap.focused,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        });
        snap.active = 0;
    }
    snap
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            ply_config::private::create_dir(parent)
                .with_context(|| format!("create_dir_all {parent:?}"))?;
        }
        let db =
            Database::create(&path).with_context(|| format!("open redb at {:?}", path.as_ref()))?;
        // Every pane's scrollback is in here.
        ply_config::private::tighten(path.as_ref());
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
        Ok(Some(decode_layout(v.value())?))
    }

    pub fn save_replay(&self, name: &str, replay: &ReplaySnapshot) -> Result<()> {
        let mut bytes = REPLAY_MAGIC.to_vec();
        bytes.extend_from_slice(&postcard::to_allocvec(replay)?);
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(REPLAYS)?;
            table.insert(name, bytes.as_slice())?;
        }
        txn.commit()?;
        Ok(())
    }

    /// A replay that doesn't decode is not worth failing a restore over —
    /// the pane still comes back, just without its scrollback — so anything
    /// unrecognised reads as `None` and is overwritten by the next save.
    pub fn load_replay(&self, name: &str) -> Result<Option<ReplaySnapshot>> {
        let txn = self.db.begin_read()?;
        let table = txn.open_table(REPLAYS)?;
        let Some(v) = table.get(name)? else {
            return Ok(None);
        };
        let Some(body) = v.value().strip_prefix(REPLAY_MAGIC) else {
            tracing::debug!(%name, "ignoring pre-magic replay blob");
            return Ok(None);
        };
        match postcard::take_from_bytes::<ReplaySnapshot>(body) {
            Ok((r, [])) => Ok(Some(r)),
            _ => {
                tracing::warn!(%name, "discarding undecodable replay snapshot");
                Ok(None)
            }
        }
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
}

pub fn default_path() -> PathBuf {
    if let Ok(dir) = std::env::var("PLY_STATE_DIR") {
        return PathBuf::from(dir).join("state.redb");
    }
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("ply").join("state.redb");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".ply").join("state.redb");
    }
    PathBuf::from("/tmp").join(format!(
        "ply-{}-state.redb",
        std::env::var("USER").unwrap_or_else(|_| "anon".into())
    ))
}

/// Default state-file path. PLY_STATE_DIR overrides; otherwise prefers
/// $XDG_DATA_HOME/ply, then $HOME/.ply, then /tmp.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_v1_layout_without_cwds() {
        let v1 = LayoutSnapshotV1Write {
            tree: ply_protocol::TreeNode::Leaf(PaneId(7)),
            focused: PaneId(7),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
        };
        let bytes = postcard::to_allocvec(&v1).unwrap();
        let snap = decode_layout(&bytes).unwrap();
        assert_eq!(snap.focused, PaneId(7));
        assert_eq!(snap.cols, 80);
        assert!(snap.cwds.is_empty());
        assert_eq!(snap.windows.len(), 1, "v1 decodes as one window");
    }

    /// A layout saved by a plyd from before the master flag (two tabs,
    /// one with a float) comes back whole, with the flag off.
    #[test]
    fn decodes_v6_layout_without_master_flag() {
        #[derive(serde::Serialize)]
        struct W {
            name: String,
            tree: ply_protocol::TreeNode,
            focused: PaneId,
            zoomed: Option<PaneId>,
            sync: bool,
            floating: Vec<ply_protocol::FloatSnapshot>,
            floating_visible: bool,
        }
        #[derive(serde::Serialize)]
        struct L {
            tree: ply_protocol::TreeNode,
            focused: PaneId,
            cols: u16,
            rows: u16,
            pane_names: std::collections::HashMap<PaneId, String>,
            cwds: std::collections::HashMap<PaneId, String>,
            windows: Vec<W>,
            active: usize,
        }
        let win = |n: u64, float: bool| W {
            name: n.to_string(),
            tree: ply_protocol::TreeNode::Leaf(PaneId(n)),
            focused: PaneId(n),
            zoomed: None,
            sync: n == 2,
            floating: if float {
                vec![ply_protocol::FloatSnapshot {
                    pane: PaneId(9),
                    x: 1,
                    y: 2,
                    w: 30,
                    h: 10,
                }]
            } else {
                Vec::new()
            },
            floating_visible: float,
        };
        let v6 = L {
            tree: ply_protocol::TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
            cwds: Default::default(),
            windows: vec![win(1, false), win(2, true)],
            active: 1,
        };
        let bytes = postcard::to_allocvec(&v6).unwrap();
        let snap = decode_layout(&bytes).unwrap();
        assert_eq!(snap.windows.len(), 2);
        assert_eq!(snap.active, 1);
        assert_eq!(snap.protocol, 6);
        assert!(snap.windows[1].sync);
        assert_eq!(snap.windows[1].floating.len(), 1);
        assert!(snap.windows[1].floating_visible);
        assert!(snap.windows.iter().all(|w| !w.master && w.masters == 1));
        // And the current shape round-trips with the flag and the count.
        let mut snap = snap;
        snap.windows[0].master = true;
        snap.windows[0].masters = 3;
        let bytes = postcard::to_allocvec(&snap).unwrap();
        let back = decode_layout(&bytes).unwrap();
        assert!(back.windows[0].master && !back.windows[1].master);
        assert_eq!((back.windows[0].masters, back.windows[1].masters), (3, 1));
        // `protocol` is whatever was written; the daemon stamps its own.
        assert_eq!(back.protocol, 6);
    }

    /// A layout saved by 2.3.0 (today's windows, no protocol stamp) is
    /// told apart from one saved by a daemon that knew dwm tiling was
    /// the default: it decodes as protocol 15.
    #[test]
    fn decodes_v15_layout_without_protocol_stamp() {
        #[derive(serde::Serialize)]
        struct L {
            tree: ply_protocol::TreeNode,
            focused: PaneId,
            cols: u16,
            rows: u16,
            pane_names: std::collections::HashMap<PaneId, String>,
            cwds: std::collections::HashMap<PaneId, String>,
            windows: Vec<ply_protocol::WindowSnapshot>,
            active: usize,
        }
        let win = |n: u64| ply_protocol::WindowSnapshot {
            name: n.to_string(),
            tree: ply_protocol::TreeNode::Leaf(PaneId(n)),
            focused: PaneId(n),
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: n == 2,
            masters: 1,
        };
        let v15 = L {
            tree: ply_protocol::TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
            cwds: Default::default(),
            windows: vec![win(1), win(2)],
            active: 0,
        };
        let bytes = postcard::to_allocvec(&v15).unwrap();
        let snap = decode_layout(&bytes).unwrap();
        assert_eq!(snap.protocol, 15);
        assert_eq!(snap.windows.len(), 2);
        assert!(!snap.windows[0].master && snap.windows[1].master);
        // And a stamped one keeps its stamp.
        let mut snap = snap;
        snap.protocol = ply_protocol::PROTOCOL_VERSION;
        let bytes = postcard::to_allocvec(&snap).unwrap();
        assert_eq!(
            decode_layout(&bytes).unwrap().protocol,
            ply_protocol::PROTOCOL_VERSION
        );
    }

    /// A layout saved by 2.2.0 (the master flag, no master count) comes
    /// back with the flag kept and one master per tab.
    #[test]
    fn decodes_v14_layout_without_master_count() {
        #[derive(serde::Serialize)]
        struct W {
            name: String,
            tree: ply_protocol::TreeNode,
            focused: PaneId,
            zoomed: Option<PaneId>,
            sync: bool,
            floating: Vec<ply_protocol::FloatSnapshot>,
            floating_visible: bool,
            master: bool,
        }
        #[derive(serde::Serialize)]
        struct L {
            tree: ply_protocol::TreeNode,
            focused: PaneId,
            cols: u16,
            rows: u16,
            pane_names: std::collections::HashMap<PaneId, String>,
            cwds: std::collections::HashMap<PaneId, String>,
            windows: Vec<W>,
            active: usize,
        }
        let win = |n: u64, master: bool| W {
            name: n.to_string(),
            tree: ply_protocol::TreeNode::Leaf(PaneId(n)),
            focused: PaneId(n),
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master,
        };
        let v14 = L {
            tree: ply_protocol::TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
            cwds: Default::default(),
            windows: vec![win(1, true), win(2, false)],
            active: 0,
        };
        let bytes = postcard::to_allocvec(&v14).unwrap();
        let snap = decode_layout(&bytes).unwrap();
        assert_eq!(snap.protocol, 14);
        assert_eq!(snap.windows.len(), 2);
        assert!(snap.windows[0].master && !snap.windows[1].master);
        assert!(snap.windows.iter().all(|w| w.masters == 1));
    }

    #[derive(serde::Serialize)]
    struct LayoutSnapshotV1Write {
        tree: ply_protocol::TreeNode,
        focused: PaneId,
        cols: u16,
        rows: u16,
        pane_names: std::collections::HashMap<PaneId, String>,
    }

    #[test]
    fn rename_moves_layout() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        let snap = LayoutSnapshot {
            tree: ply_protocol::TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
            cwds: Default::default(),
            windows: Vec::new(),
            active: 0,
            protocol: ply_protocol::PROTOCOL_VERSION,
        };
        s.save_layout("alpha", &snap).unwrap();
        assert!(s.rename_session("alpha", "beta").unwrap());
        assert!(s.load_layout("beta").unwrap().is_some());
        assert!(s.load_layout("alpha").unwrap().is_none());
        assert!(!s.rename_session("nope", "x").unwrap());
    }

    /// The table used to hold a raw output ring, and one of those blobs
    /// deserializes into `ReplaySnapshot` cleanly — whole buffer consumed —
    /// as a single pane of unparsed PTY bytes. The length check that guards
    /// layouts can't tell the difference, so only the magic keeps it out.
    /// Stood up here as a bare postcard body, which is what the old writer
    /// left behind and what a coincidentally-valid blob looks like.
    #[test]
    fn load_replay_rejects_a_pre_magic_blob() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        let mut ring = ReplaySnapshot::default();
        ring.panes.insert(PaneId(0), vec![0xABu8; 4096]);
        let junk = postcard::to_allocvec(&ring).unwrap();
        assert!(
            matches!(
                postcard::take_from_bytes::<ReplaySnapshot>(&junk),
                Ok((_, []))
            ),
            "precondition: the unprefixed bytes really do decode as a snapshot"
        );
        {
            let txn = s.db.begin_write().unwrap();
            {
                let mut t = txn.open_table(REPLAYS).unwrap();
                t.insert("old", junk.as_slice()).unwrap();
            }
            txn.commit().unwrap();
        }
        assert!(
            s.load_replay("old").unwrap().is_none(),
            "a pre-magic blob must not be replayed into a pane"
        );
    }

    #[test]
    fn replay_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        let mut r = ReplaySnapshot::default();
        r.panes.insert(PaneId(3), b"\x1bchello".to_vec());
        s.save_replay("a", &r).unwrap();
        let got = s
            .load_replay("a")
            .unwrap()
            .expect("saved replay reads back");
        assert_eq!(got.panes.get(&PaneId(3)).unwrap().as_slice(), b"\x1bchello");
        assert!(s.load_replay("missing").unwrap().is_none());
    }

    #[test]
    fn rename_missing_returns_false() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open(dir.path().join("t.redb")).unwrap();
        assert!(!s.rename_session("ghost", "phantom").unwrap());
    }
}
