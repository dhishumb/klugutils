// Daemon storage: every session's layout and each pane's screen and
// scrollback, keyed by session name, in an SQLCipher database
// (`state.db`). Scrollback is terminal output and can hold anything a
// program printed, so the file is encrypted with a 32-byte key kept in the
// keychain (keystore.rs), never on disk beside it.
//
// When the key can't be had without asking (a locked keychain, an ACL that
// wants a click) the daemon runs with persistence off: sessions work,
// nothing is written, and `ply store status` says why. It never falls back
// to plaintext, and it never makes a new key over a state it can't open.
//
// Builds up to 2.9 kept the same two tables in redb (`state.redb`); the
// first start of this one migrates it and deletes it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use ply_protocol::{HistoryItem, LayoutSnapshot, PaneId, StoreStatus};
use rusqlite::{Connection, OptionalExtension, params};

use crate::keystore::{Found, Key, Keystore};

pub const DB_FILE: &str = "state.db";
const LEGACY_FILE: &str = "state.redb";
const LEGACY_LAYOUTS: redb::TableDefinition<&str, &[u8]> = redb::TableDefinition::new("layouts");
const LEGACY_REPLAYS: redb::TableDefinition<&str, &[u8]> = redb::TableDefinition::new("replays");
/// The state key sealed to the user's age recovery recipient, and which
/// recipient that was (an X25519 stanza doesn't name it).
const RECOVERY_BLOB: &str = "db-key.age";
const RECOVERY_SEALED_TO: &str = "db-key.age.recipient";
pub const MIN_PASSPHRASE: usize = 12;

/// Prefix on every `ReplaySnapshot` blob. The trailing byte is the format
/// version — bump it and old blobs are ignored rather than misread.
const REPLAY_MAGIC: &[u8] = b"PLYRPL\x01";

/// Shell history rows kept; each flush trims the oldest past this.
pub const HISTORY_KEEP: usize = 50_000;

/// A finished command on its way into the `history` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub ts: u64,
    pub session: String,
    pub cwd: String,
    /// Where the shell was when it finished, if that isn't `cwd` (a `cd`).
    pub dest: Option<String>,
    pub cmd: String,
    pub exit: Option<i32>,
}

pub struct Storage {
    dir: PathBuf,
    keystore: Keystore,
    account: String,
    /// Where the age recovery recipient comes from: the recipient itself
    /// (`age1…`) or a file holding it. Resolved once, at open.
    recovery_pub: Option<String>,
    inner: Mutex<Inner>,
    /// Held for the whole of an `unlock`, keychain dialog included: two
    /// windows asking at once get one dialog, and the second finds the
    /// state the first opened rather than racing it.
    unlocking: Mutex<()>,
}

#[derive(Default)]
struct Inner {
    conn: Option<Connection>,
    key: Option<Key>,
    /// Why there is no `conn`.
    locked: Option<String>,
    /// Locked before the migration could run: the old plaintext state,
    /// read (never written) so a hot-swap still finds every session's
    /// layout instead of giving each adopted pane a tab of its own.
    legacy: Option<redb::Database>,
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

pub(crate) fn decode_layout(bytes: &[u8]) -> Result<LayoutSnapshot> {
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
    /// The state in `dir`, opened, migrated or created as it needs to be.
    /// Never fails: what can't be opened leaves the daemon running with
    /// persistence off, and `status` says why.
    /// `handed`: the key the image this one replaced passed across the
    /// exec, tried before the keychain is asked anything.
    pub fn open_dir(dir: &Path, handed: Option<Key>) -> Storage {
        let recovery_pub = recovery_pub_source(cfg!(debug_assertions), |k| std::env::var(k).ok());
        Self::open_handed(dir, Keystore::from_env(dir), recovery_pub, handed)
    }

    #[cfg(test)]
    pub fn open_with(dir: &Path, keystore: Keystore, recovery_pub: Option<String>) -> Storage {
        Self::open_handed(dir, keystore, recovery_pub, None)
    }

    fn open_handed(
        dir: &Path,
        keystore: Keystore,
        recovery_pub: Option<String>,
        handed: Option<Key>,
    ) -> Storage {
        // Before the account name: it hashes the canonical path, which
        // only exists once the directory does.
        if let Err(e) = ply_config::private::create_dir(dir) {
            tracing::warn!(error = %e, ?dir, "create state dir");
        }
        let s = Storage {
            dir: dir.to_path_buf(),
            account: crate::keystore::account_for(dir),
            keystore,
            recovery_pub,
            inner: Mutex::new(Inner::default()),
            unlocking: Mutex::new(()),
        };
        match s.resolve(false, handed) {
            Ok(line) => tracing::info!("state: {line}"),
            Err(e) => tracing::warn!("state: locked: {e:#}"),
        }
        s
    }

    pub fn is_open(&self) -> bool {
        self.inner.lock().unwrap().conn.is_some()
    }

    /// The key the state is open with, for handing to the next image.
    pub fn key(&self) -> Option<Key> {
        self.inner.lock().unwrap().key.clone()
    }

    fn db_path(&self) -> PathBuf {
        self.dir.join(DB_FILE)
    }

    /// Find the key and open (or migrate to, or create) `state.db` with
    /// it. The slow parts (the keychain, a migration) run without the
    /// lock, so saves from session tasks never wait on a dialog.
    fn resolve(&self, interactive: bool, handed: Option<Key>) -> Result<String> {
        match self.prepare(interactive, handed) {
            Ok((conn, key, line)) => {
                let mut inner = self.inner.lock().unwrap();
                *inner = Inner {
                    conn: Some(conn),
                    key: Some(key.clone()),
                    locked: None,
                    legacy: None,
                };
                drop(inner);
                self.after_open(&key);
                Ok(line)
            }
            Err(e) => {
                // Opened meanwhile (a `recover`): a failed attempt never
                // takes an open state back to locked, which would stop
                // every save until the next unlock.
                if self.is_open() {
                    return Err(e);
                }
                let legacy = self.dir.join(LEGACY_FILE);
                let legacy = legacy
                    .exists()
                    .then(|| redb::Database::open(&legacy).ok())
                    .flatten();
                let mut inner = self.inner.lock().unwrap();
                *inner = Inner {
                    locked: Some(format!("{e:#}")),
                    legacy,
                    ..Inner::default()
                };
                Err(e)
            }
        }
    }

    fn prepare(&self, interactive: bool, handed: Option<Key>) -> Result<(Connection, Key, String)> {
        if cfg!(debug_assertions) && self.account == "db-key" {
            bail!("a debug build never opens the real ~/.ply state");
        }
        let (db, legacy) = (self.db_path(), self.dir.join(LEGACY_FILE));
        // A hot-swap: the image before this one had the state open. A new
        // build is a new binary to the keychain (its partition is the
        // cdhash), which would have to ask; this needs nothing from it.
        if let Some(key) = handed
            && db.exists()
            && let Ok(conn) = open_db(&db, &key)
        {
            self.keep_before_upgrade(&conn, &key);
            let n = count(&conn, "layouts")?;
            return Ok((
                conn,
                key,
                format!("open with the previous image's key, {n} sessions"),
            ));
        }
        let found = self.keystore.read(&self.account, interactive);
        if db.exists() {
            let key = match found {
                Found::Key(k) => k,
                Found::Missing => bail!(
                    "no key for {} in the {}; run `ply store recover` or `ply store import`",
                    db.display(),
                    self.keystore.noun()
                ),
                Found::Unavailable(why) => bail!("{why} (run: ply store unlock)"),
            };
            let conn = open_db(&db, &key).map_err(|_| {
                anyhow::anyhow!(
                    "the {} key doesn't open {}; run `ply store recover` or `ply store import`",
                    self.keystore.noun(),
                    db.display()
                )
            })?;
            // A migration that renamed its result into place and stopped
            // before deleting what it migrated from.
            if legacy.exists() {
                remove_legacy(&legacy);
            }
            self.keep_before_upgrade(&conn, &key);
            let n = count(&conn, "layouts")?;
            return Ok((conn, key, format!("open, {n} sessions")));
        }
        let key = match found {
            // An earlier start stored a key and stopped short of the db.
            Found::Key(k) => k,
            Found::Missing => self.new_key(interactive)?,
            Found::Unavailable(why) => bail!("{why} (run: ply store unlock)"),
        };
        if legacy.exists() {
            let (l, r) = migrate(&legacy, &db, &key, Some(self))?;
            remove_legacy(&legacy);
            let conn = open_db(&db, &key)?;
            return Ok((
                conn,
                key,
                format!("migrated {l} sessions and {r} screens from state.redb"),
            ));
        }
        let conn = open_db(&db, &key)?;
        Ok((conn, key, "created".into()))
    }

    /// The first time a build opens the state, before it writes anything:
    /// a copy as the previous build left it, `state.db.pre-<this version>`,
    /// encrypted under the same key, 0600. The newest two are kept.
    fn keep_before_upgrade(&self, conn: &Connection, key: &Key) {
        let this = env!("CARGO_PKG_VERSION");
        let last: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| {
                r.get(0)
            })
            .optional()
            .unwrap_or(None);
        if last.as_deref() == Some(this) {
            return;
        }
        if count(conn, "layouts").unwrap_or(0) > 0 {
            let bak = self.dir.join(format!("{DB_FILE}.pre-{this}"));
            if !bak.exists() {
                match attach_copy(conn, &bak, key) {
                    Ok(()) => {
                        ply_config::private::tighten(&bak);
                        tracing::info!(?bak, "state: kept a copy from before this version");
                    }
                    Err(e) => {
                        tracing::warn!(error = %format!("{e:#}"), "state: no pre-upgrade copy")
                    }
                }
            }
            prune_pre_upgrade(&self.dir, 2);
        }
        let _ = conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('version', ?1)",
            [this],
        );
    }

    /// A new key, stored and read back before anything is encrypted with
    /// it: a key the keychain didn't keep would lock the state for good.
    fn new_key(&self, interactive: bool) -> Result<Key> {
        let key = Key::generate()?;
        if interactive {
            // `ply store unlock`: the one write that may ask.
            self.keystore.write_on_purpose(&self.account, &key)
        } else {
            self.keystore.write(&self.account, &key)
        }
        .context("store the new state key")?;
        match self.keystore.read(&self.account, false) {
            Found::Key(k) if k == key => Ok(key),
            _ => bail!("the {} didn't keep the new state key", self.keystore.noun()),
        }
    }

    /// Once open: bring old checkpoints over, and seal the key for
    /// recovery.
    fn after_open(&self, key: &Key) {
        let Ok(entries) = std::fs::read_dir(self.dir.join("checkpoints")) else {
            return self.seal_quietly(key);
        };
        for e in entries.flatten() {
            let (legacy, db) = (e.path().join(LEGACY_FILE), e.path().join(DB_FILE));
            if !legacy.exists() || db.exists() {
                continue;
            }
            match migrate(&legacy, &db, key, None) {
                Ok((l, r)) => {
                    remove_legacy(&legacy);
                    tracing::info!(l, r, "state: migrated a checkpoint");
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "state: checkpoint left as it was")
                }
            }
        }
        self.seal_quietly(key);
    }

    fn seal_quietly(&self, key: &Key) {
        match self.seal_with(key, false) {
            Ok(Some(line)) => tracing::info!("{line}"),
            Ok(None) => {}
            Err(e) => tracing::warn!("recovery: {e:#}"),
        }
    }

    /// Seal `key` to the recovery recipient when there is one and the blob
    /// is missing or sealed to someone else (or always, with `force`).
    fn seal_with(&self, key: &Key, force: bool) -> Result<Option<String>> {
        let Some(recipient) = recovery_recipient(self.recovery_pub.as_deref())? else {
            return Ok(None);
        };
        let (blob, sealed_to) = (
            self.dir.join(RECOVERY_BLOB),
            self.dir.join(RECOVERY_SEALED_TO),
        );
        let current = std::fs::read_to_string(&sealed_to).ok();
        if !force
            && blob.exists()
            && current.as_deref().map(str::trim) == Some(&recipient.to_string())
        {
            return Ok(None);
        }
        let sealed = age::encrypt(&recipient, &key.0).context("seal the key")?;
        ply_config::private::write(&blob, sealed)?;
        ply_config::private::write(&sealed_to, format!("{recipient}\n"))?;
        Ok(Some(format!("recovery: key sealed to {recipient}")))
    }

    /// Run `f` on the open database; when it's locked, `locked` instead.
    fn with_db<T>(&self, locked: T, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let inner = self.inner.lock().unwrap();
        match &inner.conn {
            Some(c) => f(c),
            None => Ok(locked),
        }
    }

    fn open_or_say(&self) -> Result<std::sync::MutexGuard<'_, Inner>> {
        let inner = self.inner.lock().unwrap();
        if inner.conn.is_none() {
            bail!(
                "the state is locked: {}",
                inner.locked.as_deref().unwrap_or("not open")
            );
        }
        Ok(inner)
    }

    pub fn save_layout(&self, name: &str, layout: &LayoutSnapshot) -> Result<()> {
        let bytes = postcard::to_allocvec(layout)?;
        self.with_db((), |c| {
            c.execute(
                "INSERT OR REPLACE INTO layouts (name, blob) VALUES (?1, ?2)",
                params![name, bytes],
            )?;
            Ok(())
        })
    }

    pub fn load_layout(&self, name: &str) -> Result<Option<LayoutSnapshot>> {
        let blob = match self.legacy_get(LEGACY_LAYOUTS, name) {
            Some(b) => Some(b),
            None => self.with_db(None, |c| get(c, "layouts", name))?,
        };
        blob.map(|b| decode_layout(&b)).transpose()
    }

    pub fn save_replay(&self, name: &str, replay: &ReplaySnapshot) -> Result<()> {
        let mut bytes = REPLAY_MAGIC.to_vec();
        bytes.extend_from_slice(&postcard::to_allocvec(replay)?);
        self.with_db((), |c| {
            c.execute(
                "INSERT OR REPLACE INTO replays (name, blob) VALUES (?1, ?2)",
                params![name, bytes],
            )?;
            Ok(())
        })
    }

    /// A replay that doesn't decode is not worth failing a restore over —
    /// the pane still comes back, just without its scrollback — so anything
    /// unrecognised reads as `None` and is overwritten by the next save.
    pub fn load_replay(&self, name: &str) -> Result<Option<ReplaySnapshot>> {
        let v = match self.legacy_get(LEGACY_REPLAYS, name) {
            Some(b) => Some(b),
            None => self.with_db(None, |c| get(c, "replays", name))?,
        };
        let Some(v) = v else {
            return Ok(None);
        };
        let Some(body) = v.strip_prefix(REPLAY_MAGIC) else {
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

    /// A row from the plaintext state a locked migration left in place.
    fn legacy_get(&self, def: redb::TableDefinition<&str, &[u8]>, name: &str) -> Option<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        let db = inner.legacy.as_ref()?;
        let txn = db.begin_read().ok()?;
        let table = txn.open_table(def).ok()?;
        let v = table.get(name).ok()??;
        Some(v.value().to_vec())
    }

    pub fn list_session_names(&self) -> Result<Vec<String>> {
        self.with_db(Vec::new(), |c| {
            let mut st = c.prepare("SELECT name FROM layouts ORDER BY name")?;
            let names = st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(names)
        })
    }

    /// Move a session's persisted layout + replays from `old` to `new` in a
    /// single transaction. Returns `Ok(false)` if `old` has no persisted state
    /// (the in-memory session may still exist; that's the caller's problem).
    pub fn rename_session(&self, old: &str, new: &str) -> Result<bool> {
        let mut inner = self.inner.lock().unwrap();
        let Some(c) = inner.conn.as_mut() else {
            return Ok(false);
        };
        let tx = c.transaction()?;
        let mut moved = 0;
        for table in ["layouts", "replays"] {
            moved += tx.execute(
                &format!("UPDATE OR REPLACE {table} SET name = ?2 WHERE name = ?1"),
                params![old, new],
            )?;
        }
        tx.commit()?;
        Ok(moved > 0)
    }

    /// Wipe every session entry on disk. Used by the GUI's
    /// "clear all sessions" chord — pairs with `Mux::clear_all` which
    /// kills the running shells in memory.
    pub fn clear_all_sessions(&self) -> Result<()> {
        self.with_db((), |c| {
            c.execute_batch("DELETE FROM layouts; DELETE FROM replays;")?;
            Ok(())
        })
    }

    /// Append finished commands, oldest first, and trim the table to the
    /// newest `HISTORY_KEEP`, in one transaction. Called from the cheap
    /// persist tick with whatever finished since the last one.
    pub fn append_history(&self, rows: &[HistoryRow]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut inner = self.inner.lock().unwrap();
        let Some(c) = inner.conn.as_mut() else {
            return Ok(());
        };
        let tx = c.transaction()?;
        insert_history(&tx, rows)?;
        trim_history(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Commands newest first, one row per distinct command line (its latest
    /// run), keeping those that contain `query` (ASCII case ignored).
    pub fn query_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryItem>> {
        self.with_db(Vec::new(), |c| {
            let mut st = c.prepare(
                "SELECT ts, session, cwd, cmd, exit FROM history
                 WHERE ?1 = '' OR instr(lower(cmd), lower(?1)) > 0
                 ORDER BY id DESC",
            )?;
            let mut rows = st.query([query])?;
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            while out.len() < limit
                && let Some(r) = rows.next()?
            {
                let cmd: String = r.get(3)?;
                if !seen.insert(cmd.clone()) {
                    continue;
                }
                out.push(HistoryItem {
                    ts: r.get::<_, i64>(0)? as u64,
                    session: r.get(1)?,
                    cwd: r.get(2)?,
                    cmd,
                    exit: r.get(4)?,
                });
            }
            Ok(out)
        })
    }

    /// Directories by frecency at `now` (unix seconds): every command that
    /// ran in one, or `cd`'d to it, is a visit. Only those containing
    /// `query` (ASCII case ignored) and that `exists` says are still there.
    pub fn query_dirs(
        &self,
        query: &str,
        limit: usize,
        now: u64,
        exists: impl Fn(&str) -> bool,
    ) -> Result<Vec<HistoryItem>> {
        // Grouped here rather than by SQL: a GROUP BY over the union of
        // both columns sorts every visit, and costs several times this.
        let needle = query.to_ascii_lowercase();
        let visits: Vec<(String, u64, u64)> = self.with_db(Vec::new(), |c| {
            let mut st = c.prepare("SELECT cwd, dest, ts FROM history")?;
            let mut rows = st.query([])?;
            let mut by_dir: std::collections::HashMap<String, (u64, u64)> = Default::default();
            let mut visit = |dir: String, ts: u64| {
                if dir.is_empty() {
                    return;
                }
                let e = by_dir.entry(dir).or_insert((0, 0));
                e.0 += 1;
                e.1 = e.1.max(ts);
            };
            while let Some(r) = rows.next()? {
                let ts = r.get::<_, i64>(2)? as u64;
                visit(r.get(0)?, ts);
                if let Some(dest) = r.get::<_, Option<String>>(1)? {
                    visit(dest, ts);
                }
            }
            Ok(by_dir
                .into_iter()
                .filter(|(d, _)| needle.is_empty() || d.to_ascii_lowercase().contains(&needle))
                .map(|(d, (n, last))| (d, n, last))
                .collect())
        })?;
        Ok(rank_dirs(visits, now)
            .into_iter()
            .filter(|(dir, _)| exists(dir))
            .take(limit)
            .map(|(cwd, ts)| HistoryItem {
                ts,
                session: String::new(),
                cwd,
                cmd: String::new(),
                exit: None,
            })
            .collect())
    }

    /// `clear history` in the palette. Sessions are not touched, and
    /// "clear all sessions" doesn't touch this: the history is the
    /// commands, not the panes they ran in.
    pub fn clear_history(&self) -> Result<()> {
        self.with_db((), |c| {
            c.execute_batch("DELETE FROM history;")?;
            Ok(())
        })
    }

    pub fn delete_session(&self, name: &str) -> Result<()> {
        self.with_db((), |c| {
            c.execute("DELETE FROM layouts WHERE name = ?1", [name])?;
            c.execute("DELETE FROM replays WHERE name = ?1", [name])?;
            Ok(())
        })
    }

    pub fn status(&self) -> StoreStatus {
        let (state, reason, sessions) = {
            let inner = self.inner.lock().unwrap();
            match &inner.conn {
                Some(c) => ("open", None, count(c, "layouts").unwrap_or(0)),
                None => ("locked", inner.locked.clone(), 0),
            }
        };
        let blob = self.dir.join(RECOVERY_BLOB);
        let sealed_to = std::fs::read_to_string(self.dir.join(RECOVERY_SEALED_TO))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let recipient = recovery_recipient(self.recovery_pub.as_deref())
            .ok()
            .flatten()
            .map(|r| r.to_string());
        let recovery = match (blob.exists(), &recipient, &sealed_to) {
            (false, _, _) => "none",
            (true, Some(r), Some(s)) if r == s => "sealed",
            (true, _, _) => "stale",
        };
        StoreStatus {
            state: state.into(),
            reason,
            db: self.db_path().display().to_string(),
            keystore: self.keystore.kind().into(),
            account: self.account.clone(),
            sessions: sessions as u32,
            recovery: recovery.into(),
            recipient,
            sealed_to,
            blob: blob.exists().then(|| blob.display().to_string()),
        }
    }

    /// `ply store unlock`: read the key again, letting the keychain ask.
    /// When the state is already open (a hot-swap handed the key over),
    /// it still asks once, so this build can read the key on its own at
    /// the next cold start.
    pub fn unlock(&self) -> Result<String> {
        let _one_at_a_time = self.unlocking.lock().unwrap_or_else(|e| e.into_inner());
        let Some(key) = self.key() else {
            return self.resolve(true, None);
        };
        match self.keystore.read(&self.account, true) {
            Found::Key(k) if k == key => Ok(format!(
                "the state is open, and this build can read its key from the {}",
                self.keystore.noun()
            )),
            Found::Key(_) => bail!(
                "the {} holds a different key from the one the state is open with; left as it is",
                self.keystore.noun()
            ),
            Found::Missing => {
                self.keystore.write_on_purpose(&self.account, &key)?;
                Ok(format!(
                    "the state is open; its key is back in the {}",
                    self.keystore.noun()
                ))
            }
            Found::Unavailable(why) => bail!("the state is open, but {why}"),
        }
    }

    /// `ply store seal`.
    pub fn seal(&self) -> Result<String> {
        let key = self.open_or_say()?.key.clone().expect("open has a key");
        match self.seal_with(&key, true)? {
            Some(line) => Ok(line),
            None => bail!(
                "no recovery recipient: set DHISHUMB_RECOVERY_PUB or create ~/.klugutils/recovery.pub"
            ),
        }
    }

    /// `ply store export`: the state re-encrypted under a passphrase
    /// (SQLCipher's own KDF), never under the keychain key.
    pub fn export(&self, path: &Path, passphrase: &[u8]) -> Result<String> {
        let pass = passphrase_str(passphrase)?;
        if path.exists() {
            bail!("{} already exists", path.display());
        }
        let inner = self.open_or_say()?;
        let c = inner.conn.as_ref().expect("checked");
        let n = count(c, "layouts")?;
        attach_export(c, path, pass)?;
        drop(inner);
        ply_config::private::tighten(path);
        // Prove the file opens with the passphrase before saying it's done.
        let check = open_with_passphrase(path, pass)?;
        if count(&check, "layouts")? != n {
            let _ = std::fs::remove_file(path);
            bail!("the export didn't read back; nothing written");
        }
        Ok(format!("exported {n} sessions to {}", path.display()))
    }

    /// `ply store import`: an export's sessions in place of this state's,
    /// re-encrypted under this machine's key. Refuses a state that has
    /// sessions unless `replace`, which first keeps it aside, encrypted.
    pub fn import(&self, path: &Path, passphrase: &[u8], replace: bool) -> Result<String> {
        let pass = passphrase_str(passphrase)?;
        let src = open_with_passphrase(path, pass)?;
        let integrity: String = src.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            bail!("{} is damaged: {integrity}", path.display());
        }
        let layouts = all_rows(&src, "layouts")?;
        let replays = all_rows(&src, "replays")?;
        // Exports made before the history table have none.
        let history = all_history(&src)?;
        drop(src);

        let mut inner = self.open_or_say()?;
        let key = inner.key.clone().expect("open has a key");
        let c = inner.conn.as_mut().expect("checked");
        let have = count(c, "layouts")?;
        let mut kept = String::new();
        if have > 0 {
            if !replace {
                bail!(
                    "the state already has {have} sessions; --replace keeps them aside and imports anyway"
                );
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let bak = self.dir.join(format!("{DB_FILE}.bak-{stamp}"));
            attach_copy(c, &bak, &key)?;
            ply_config::private::tighten(&bak);
            kept = format!(" (the previous {have} kept in {})", bak.display());
        }
        let tx = c.transaction()?;
        tx.execute_batch("DELETE FROM layouts; DELETE FROM replays;")?;
        for (table, rows) in [("layouts", &layouts), ("replays", &replays)] {
            let mut st =
                tx.prepare(&format!("INSERT INTO {table} (name, blob) VALUES (?1, ?2)"))?;
            for (name, blob) in rows {
                st.execute(params![name, blob])?;
            }
        }
        // The export's history replaces this state's along with the
        // sessions (`--replace`, which kept both aside above). Into a state
        // with no sessions it is merged with what's there: the few commands
        // a fresh machine ran before the import shouldn't need `--replace`.
        if !history.is_empty() {
            let mut merged = history;
            if have == 0 {
                let mut st = tx
                    .prepare("SELECT ts, session, cwd, dest, cmd, exit FROM history ORDER BY id")?;
                let local = st
                    .query_map([], history_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                merged.extend(local);
                // Stable: equal stamps keep each side's own order.
                merged.sort_by_key(|r| r.ts);
            }
            tx.execute_batch("DELETE FROM history;")?;
            insert_history(&tx, &merged)?;
            trim_history(&tx)?;
        }
        tx.commit()?;
        if count(c, "layouts")? != layouts.len() {
            bail!("the import didn't read back");
        }
        Ok(format!("imported {} sessions{kept}", layouts.len()))
    }

    /// `ply store recover`: a key the CLI decrypted from the recovery
    /// blob. Proved against `state.db` before it is stored, and never
    /// stored over a keychain key that already opens it.
    pub fn recover(&self, key: Key) -> Result<String> {
        if self.inner.lock().unwrap().conn.is_some() {
            return Ok("the state is already open; nothing to recover".into());
        }
        let db = self.db_path();
        if !db.exists() {
            bail!("there is no encrypted state at {} to recover", db.display());
        }
        let conn = open_db(&db, &key)
            .map_err(|_| anyhow::anyhow!("that recovery key doesn't open {}", db.display()))?;
        let stored = match self.keystore.read(&self.account, false) {
            Found::Key(k) if open_db(&db, &k).is_ok() => k,
            _ => {
                self.keystore
                    .write(&self.account, &key)
                    .context("store the recovered key")?;
                match self.keystore.read(&self.account, false) {
                    Found::Key(k) if k == key => k,
                    _ => bail!("the {} didn't keep the recovered key", self.keystore.noun()),
                }
            }
        };
        let n = count(&conn, "layouts")?;
        *self.inner.lock().unwrap() = Inner {
            conn: Some(conn),
            key: Some(stored.clone()),
            locked: None,
            legacy: None,
        };
        self.after_open(&stored);
        Ok(format!("recovered: the state is open, {n} sessions"))
    }

    /// A consistent encrypted copy (same key), for `ply checkpoint`.
    pub fn snapshot(&self, path: &Path) -> Result<String> {
        let inner = self.open_or_say()?;
        let key = inner.key.clone().expect("open has a key");
        let c = inner.conn.as_ref().expect("checked");
        let _ = std::fs::remove_file(path);
        attach_copy(c, path, &key)?;
        ply_config::private::tighten(path);
        Ok(format!("copied the state to {}", path.display()))
    }
}

/// `plyd --check-key`: can this binary read the state key and does it
/// open `state.db`? The installer runs it in the foreground before a
/// swap, so the one keychain prompt a new build needs is answered there,
/// by the user, and never by a daemon with every shell waiting on it.
/// Reads only; nothing is written or created.
/// `may_ask` false (`PLY_CHECK_KEY_QUIET`, a window's `restart now` on
/// Linux): the quiet read only, so nothing puts up a keyring dialog.
pub fn check_key(dir: &Path, may_ask: bool) -> Result<String> {
    let db = dir.join(DB_FILE);
    if !db.exists() {
        return Ok("no encrypted state yet; nothing to check".into());
    }
    let keystore = Keystore::from_env(dir);
    let account = crate::keystore::account_for(dir);
    let opens = |k: &Key| -> bool {
        Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|c| {
                c.execute_batch(&format!("PRAGMA key = \"x'{}'\";", k.hex()))?;
                c.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .is_ok()
    };
    let quiet = keystore.read(&account, false);
    let found = match quiet {
        Found::Key(k) => Found::Key(k),
        // The prompt, if there is one, comes up here.
        _ if may_ask => keystore.read(&account, true),
        other => other,
    };
    match found {
        Found::Key(k) if opens(&k) => Ok(format!(
            "this build reads the state key from the {}",
            keystore.noun()
        )),
        Found::Key(_) => bail!("the {} key doesn't open {}", keystore.noun(), db.display()),
        Found::Missing => bail!("no key for {} in the {}", db.display(), keystore.noun()),
        Found::Unavailable(why) => bail!("{why}"),
    }
}

/// Open (creating if need be) an SQLCipher database with a raw key, and
/// prove the key is right before anything else touches it.
fn open_db(path: &Path, key: &Key) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("open {path:?}"))?;
    // First statement, always. A raw key: no passphrase KDF to run.
    conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.hex()))?;
    // A wrong key shows on the first read: "file is not a database".
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .context("the key doesn't open it")?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS layouts (name TEXT PRIMARY KEY, blob BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS replays (name TEXT PRIMARY KEY, blob BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS history (
             id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, session TEXT NOT NULL,
             cwd TEXT NOT NULL, dest TEXT, cmd TEXT NOT NULL, exit INTEGER);",
    )?;
    // SQLite makes its files 0644; the -wal and -shm exist from here on.
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        ply_config::private::tighten(Path::new(&p));
    }
    Ok(conn)
}

fn open_with_passphrase(path: &Path, pass: &str) -> Result<Connection> {
    if !path.is_file() {
        bail!("{} doesn't exist", path.display());
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.pragma_update(None, "key", pass)?;
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('layouts', 'replays')",
            [],
            |r| r.get(0),
        )
        .map_err(|_| anyhow::anyhow!("wrong passphrase, or not a ply export"))?;
    if tables != 2 {
        bail!("wrong passphrase, or not a ply export");
    }
    Ok(conn)
}

/// The open database, copied into a new file under a passphrase.
fn attach_export(c: &Connection, path: &Path, pass: &str) -> Result<()> {
    c.execute(
        "ATTACH DATABASE ?1 AS export KEY ?2",
        params![path.to_string_lossy(), pass],
    )?;
    let done = c.query_row("SELECT sqlcipher_export('export')", [], |_| Ok(()));
    c.execute_batch("DETACH DATABASE export")?;
    done.context("export")?;
    Ok(())
}

/// The open database, copied into a new file under the same raw key.
fn attach_copy(c: &Connection, path: &Path, key: &Key) -> Result<()> {
    c.execute(
        "ATTACH DATABASE ?1 AS copy KEY ?2",
        params![path.to_string_lossy(), format!("x'{}'", key.hex())],
    )?;
    let done = c.query_row("SELECT sqlcipher_export('copy')", [], |_| Ok(()));
    c.execute_batch("DETACH DATABASE copy")?;
    done.context("copy")?;
    Ok(())
}

fn passphrase_str(p: &[u8]) -> Result<&str> {
    let s = std::str::from_utf8(p).context("the passphrase isn't UTF-8")?;
    if s.chars().count() < MIN_PASSPHRASE {
        bail!("the passphrase must be at least {MIN_PASSPHRASE} characters");
    }
    Ok(s)
}

fn get(c: &Connection, table: &str, name: &str) -> Result<Option<Vec<u8>>> {
    Ok(c.query_row(
        &format!("SELECT blob FROM {table} WHERE name = ?1"),
        [name],
        |r| r.get(0),
    )
    .optional()?)
}

fn count(c: &Connection, table: &str) -> Result<usize> {
    let n: i64 = c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
    Ok(n as usize)
}

fn history_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        ts: r.get::<_, i64>(0)? as u64,
        session: r.get(1)?,
        cwd: r.get(2)?,
        dest: r.get(3)?,
        cmd: r.get(4)?,
        exit: r.get(5)?,
    })
}

/// Every history row of an export, oldest first; none from an export made
/// before there was a history table.
fn all_history(c: &Connection) -> Result<Vec<HistoryRow>> {
    let has: i64 = c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'history'",
        [],
        |r| r.get(0),
    )?;
    if has == 0 {
        return Ok(Vec::new());
    }
    let mut st = c.prepare("SELECT ts, session, cwd, dest, cmd, exit FROM history ORDER BY id")?;
    let rows = st
        .query_map([], history_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn insert_history(c: &Connection, rows: &[HistoryRow]) -> Result<()> {
    let mut st = c.prepare_cached(
        "INSERT INTO history (ts, session, cwd, dest, cmd, exit) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for r in rows {
        st.execute(params![
            r.ts as i64,
            r.session,
            r.cwd,
            r.dest,
            r.cmd,
            r.exit
        ])?;
    }
    Ok(())
}

/// Keep the newest `HISTORY_KEEP` rows. Ids only grow, so "newest" is the
/// highest ids, and the cut is one range delete on the primary key.
fn trim_history(c: &Connection) -> Result<()> {
    c.execute(
        "DELETE FROM history WHERE id <= (SELECT id FROM history ORDER BY id DESC LIMIT 1 OFFSET ?1)",
        [HISTORY_KEEP as i64],
    )?;
    Ok(())
}

/// zoxide's frecency: visits × a weight for how long ago the last one was
/// (within the hour ×4, the day ×2, the week ×½, older ×¼). Best first;
/// a tie goes to the more recent. `(dir, visits, last)` in, `(dir, last)`
/// out.
fn rank_dirs(visits: Vec<(String, u64, u64)>, now: u64) -> Vec<(String, u64)> {
    let weight = |last: u64| -> f64 {
        let age = now.saturating_sub(last);
        match age {
            a if a < 60 * 60 => 4.0,
            a if a < 24 * 60 * 60 => 2.0,
            a if a < 7 * 24 * 60 * 60 => 0.5,
            _ => 0.25,
        }
    };
    let mut scored: Vec<(f64, String, u64)> = visits
        .into_iter()
        .map(|(dir, n, last)| (n as f64 * weight(last), dir, last))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.2.cmp(&a.2)));
    scored.into_iter().map(|(_, d, last)| (d, last)).collect()
}

fn all_rows(c: &Connection, table: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut st = c.prepare(&format!("SELECT name, blob FROM {table} ORDER BY name"))?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Copy a redb `state.redb` into a new SQLCipher `db`, in one transaction,
/// and prove it: integrity check and row counts, then again after closing
/// it and opening it with the key read back from the keystore (`store`),
/// or with `key` for a checkpoint. Only then is it renamed into place. The
/// caller deletes `legacy`; any failure leaves it untouched for the next
/// start.
fn migrate(legacy: &Path, db: &Path, key: &Key, store: Option<&Storage>) -> Result<(usize, usize)> {
    let old = redb::Database::open(legacy).with_context(|| format!("open {legacy:?}"))?;
    let read = |def: redb::TableDefinition<&str, &[u8]>| -> Result<Vec<(String, Vec<u8>)>> {
        use redb::ReadableTable;
        let txn = old.begin_read()?;
        let table = match txn.open_table(def) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in table.iter()? {
            let (k, v) = entry?;
            out.push((k.value().to_string(), v.value().to_vec()));
        }
        Ok(out)
    };
    let layouts = read(LEGACY_LAYOUTS)?;
    let replays = read(LEGACY_REPLAYS)?;
    drop(old);

    let mut tmp = db.as_os_str().to_owned();
    tmp.push(".migrating");
    let tmp = PathBuf::from(tmp);
    remove_db_files(&tmp);
    let result = (|| -> Result<()> {
        let mut c = open_db(&tmp, key)?;
        let tx = c.transaction()?;
        for (table, rows) in [("layouts", &layouts), ("replays", &replays)] {
            let mut st =
                tx.prepare(&format!("INSERT INTO {table} (name, blob) VALUES (?1, ?2)"))?;
            for (name, blob) in rows {
                st.execute(params![name, blob])?;
            }
        }
        tx.commit()?;
        verify(&c, layouts.len(), replays.len())?;
        // One file to rename: fold the WAL back in.
        c.execute_batch("PRAGMA journal_mode = DELETE;")?;
        drop(c);
        let again = match store {
            Some(s) => match s.keystore.read(&s.account, false) {
                Found::Key(k) => k,
                _ => bail!("couldn't read the key back from the {}", s.keystore.noun()),
            },
            None => key.clone(),
        };
        let c = open_db(&tmp, &again)?;
        verify(&c, layouts.len(), replays.len())?;
        c.execute_batch("PRAGMA journal_mode = DELETE;")?;
        drop(c);
        std::fs::rename(&tmp, db).context("rename into place")?;
        if let Some(dir) = db.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        remove_db_files(&tmp);
    }
    result.map(|()| (layouts.len(), replays.len()))
}

fn verify(c: &Connection, layouts: usize, replays: usize) -> Result<()> {
    let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        bail!("integrity check: {integrity}");
    }
    let (l, r) = (count(c, "layouts")?, count(c, "replays")?);
    if (l, r) != (layouts, replays) {
        bail!("row counts {l}/{r}, expected {layouts}/{replays}");
    }
    Ok(())
}

/// Keep the newest `keep` `state.db.pre-*` copies.
fn prune_pre_upgrade(dir: &Path, keep: usize) {
    let prefix = format!("{DB_FILE}.pre-");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    found.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    for (_, p) in found.into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}

fn remove_db_files(p: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut f = p.as_os_str().to_owned();
        f.push(suffix);
        let _ = std::fs::remove_file(&f);
    }
}

fn remove_legacy(legacy: &Path) {
    match std::fs::remove_file(legacy) {
        Ok(()) => tracing::info!(?legacy, "state: removed the plaintext state"),
        Err(e) => tracing::warn!(error = %e, ?legacy, "state: couldn't remove the plaintext state"),
    }
}

/// Where the recovery recipient comes from: `DHISHUMB_RECOVERY_PUB`, else
/// `~/.klugutils/recovery.pub` (`$KLUG_HOME/recovery.pub`,
/// [`klug_paths::recovery_pub`]; never the old
/// `~/.config/dhishumb/recovery.pub`).
/// A debug build reads none of them, only
/// `PLY_TEST_RECOVERY_PUB`, the way its keystore is a directory: every
/// scratch plyd a test starts is a debug build, and one that inherited
/// the user's environment would seal its throwaway key to their real
/// recovery recipient. `var` reads the environment.
fn recovery_pub_source(debug: bool, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    if debug {
        return var("PLY_TEST_RECOVERY_PUB");
    }
    if let Some(r) = var("DHISHUMB_RECOVERY_PUB") {
        return Some(r);
    }
    klug_paths::recovery_pub_in(&VarEnv(&var)).map(|p| p.to_string_lossy().into_owned())
}

/// The environment as `recovery_pub_source`'s `var` reads it, for
/// klug-paths. No password database: the recipient's file follows `$HOME`.
struct VarEnv<'a, F: Fn(&str) -> Option<String>>(&'a F);

impl<F: Fn(&str) -> Option<String>> klug_paths::Env for VarEnv<'_, F> {
    fn var_os(&self, key: &str) -> Option<std::ffi::OsString> {
        (self.0)(key).map(Into::into)
    }

    fn passwd_home(&self) -> Option<PathBuf> {
        None
    }
}

/// The age X25519 recipient the key is sealed to, from `source`: the
/// recipient itself (`age1…`) or a file holding it. A missing file is no
/// recipient. Only the public half; nothing here can decrypt.
fn recovery_recipient(source: Option<&str>) -> Result<Option<age::x25519::Recipient>> {
    let Some(source) = source else {
        return Ok(None);
    };
    let text = if source.trim().starts_with("age1") {
        source.to_string()
    } else {
        match std::fs::read_to_string(source) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {source}")),
        }
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("age1"))
        .context("no age1… recipient in the recovery key file")?;
    line.parse()
        .map(Some)
        .map_err(|e| anyhow::anyhow!("recovery recipient: {e}"))
}

/// Where the state lives. PLY_STATE_DIR overrides; otherwise
/// $XDG_DATA_HOME/ply, then ply's folder (`~/.klugutils/data/ply`), then
/// /tmp: [`ply_config::paths::state_dir`].
pub fn default_dir() -> PathBuf {
    ply_config::paths::state_dir()
}

/// A state in `dir` with its key in a directory keystore beside it, for
/// tests: never a real keychain.
#[cfg(test)]
pub fn scratch(dir: &Path) -> Storage {
    let keys = dir.join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    let s = Storage::open_with(dir, Keystore::Dir(keys), None);
    assert!(s.status().state == "open", "{:?}", s.status());
    s
}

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
        let s = scratch(dir.path());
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
        let s = scratch(dir.path());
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
        s.with_db((), |c| {
            c.execute(
                "INSERT INTO replays (name, blob) VALUES ('old', ?1)",
                [&junk],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            s.load_replay("old").unwrap().is_none(),
            "a pre-magic blob must not be replayed into a pane"
        );
    }

    #[test]
    fn replay_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let s = scratch(dir.path());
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
        let s = scratch(dir.path());
        assert!(!s.rename_session("ghost", "phantom").unwrap());
    }

    // ---- the encrypted state. Fake data only, scratch dirs only, and a
    // directory keystore: no test reads or writes a real keychain item.

    /// Fake terminal output standing in for a secret a pane printed.
    const FAKE_SECRET: &[u8] = b"FAKE_TOKEN=ply-test-not-a-real-secret-0123";

    fn layout() -> LayoutSnapshot {
        LayoutSnapshot {
            tree: ply_protocol::TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: Default::default(),
            cwds: Default::default(),
            windows: Vec::new(),
            active: 0,
            protocol: ply_protocol::PROTOCOL_VERSION,
        }
    }

    fn replay() -> ReplaySnapshot {
        let mut r = ReplaySnapshot::default();
        r.panes.insert(PaneId(1), FAKE_SECRET.to_vec());
        r
    }

    /// What 2.9 left: a plaintext redb with two sessions, one screen.
    fn write_legacy(path: &Path) {
        let db = redb::Database::create(path).unwrap();
        let txn = db.begin_write().unwrap();
        {
            let mut l = txn.open_table(LEGACY_LAYOUTS).unwrap();
            let bytes = postcard::to_allocvec(&layout()).unwrap();
            l.insert("alpha", bytes.as_slice()).unwrap();
            l.insert("beta", bytes.as_slice()).unwrap();
            let mut r = txn.open_table(LEGACY_REPLAYS).unwrap();
            let mut blob = REPLAY_MAGIC.to_vec();
            blob.extend_from_slice(&postcard::to_allocvec(&replay()).unwrap());
            r.insert("alpha", blob.as_slice()).unwrap();
        }
        txn.commit().unwrap();
    }

    fn keys_in(dir: &Path) -> Keystore {
        let keys = dir.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        Keystore::Dir(keys)
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_plaintext_state_migrates_encrypted_and_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        write_legacy(&dir.path().join(LEGACY_FILE));
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        let st = s.status();
        assert_eq!(st.state, "open", "{st:?}");
        assert_eq!(st.sessions, 2);
        assert!(
            !dir.path().join(LEGACY_FILE).exists(),
            "plaintext left behind"
        );
        assert_eq!(s.list_session_names().unwrap(), ["alpha", "beta"]);
        let r = s.load_replay("alpha").unwrap().unwrap();
        assert_eq!(r.panes[&PaneId(1)], FAKE_SECRET);
        drop(s);

        // Nothing on disk reads as SQLite or shows the screen's text.
        let db = dir.path().join(DB_FILE);
        let bytes = std::fs::read(&db).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3"), "not encrypted");
        assert!(!contains(&bytes, FAKE_SECRET), "the screen is in the clear");
        assert_eq!(mode(&db), 0o600);
        // A different key doesn't open it.
        assert!(open_db(&db, &Key::generate().unwrap()).is_err());
        // And it opens again from the keystore alone.
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        assert_eq!(s.status().sessions, 2);
    }

    #[test]
    fn a_state_without_its_key_stays_locked_and_no_key_is_made_over_it() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        s.save_layout("alpha", &layout()).unwrap();
        drop(s);
        let db = dir.path().join(DB_FILE);
        let before = std::fs::read(&db).unwrap();

        // Another machine, or a keychain that lost the item: no key.
        let empty = dir.path().join("other-keys");
        std::fs::create_dir_all(&empty).unwrap();
        let s = Storage::open_with(dir.path(), Keystore::Dir(empty.clone()), None);
        let st = s.status();
        assert_eq!(st.state, "locked");
        let why = st.reason.unwrap();
        assert!(
            why.contains("ply store recover") && why.contains("ply store import"),
            "{why}"
        );
        assert_eq!(
            std::fs::read_dir(&empty).unwrap().count(),
            0,
            "made a key over it"
        );
        // Persistence is off, quietly.
        s.save_layout("gamma", &layout()).unwrap();
        assert!(s.load_layout("alpha").unwrap().is_none());
        assert!(s.list_session_names().unwrap().is_empty());
        drop(s);
        assert_eq!(
            std::fs::read(&db).unwrap(),
            before,
            "a locked state was written"
        );

        // A key that doesn't open it is not replaced either.
        let wrong = Key::generate().unwrap();
        let account = crate::keystore::account_for(dir.path());
        Keystore::Dir(empty.clone())
            .write(&account, &wrong)
            .unwrap();
        let s = Storage::open_with(dir.path(), Keystore::Dir(empty.clone()), None);
        assert_eq!(s.status().state, "locked");
        match Keystore::Dir(empty).read(&account, false) {
            Found::Key(k) => assert_eq!(k, wrong, "the stored key was replaced"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_keystore_that_refuses_keeps_the_plaintext_state_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join(LEGACY_FILE);
        write_legacy(&legacy);
        let before = std::fs::read(&legacy).unwrap();
        // A keystore directory that isn't there refuses every write.
        let refusing = Keystore::Dir(dir.path().join("missing"));
        let s = Storage::open_with(dir.path(), refusing, None);
        assert_eq!(s.status().state, "locked");
        assert!(!dir.path().join(DB_FILE).exists());
        // A hot-swap adopting its panes still finds the layouts and
        // screens, read from the old file; nothing is written to it.
        assert!(s.load_layout("alpha").unwrap().is_some());
        assert_eq!(
            s.load_replay("alpha").unwrap().unwrap().panes[&PaneId(1)],
            FAKE_SECRET
        );
        s.save_layout("gamma", &layout()).unwrap();
        drop(s);
        assert_eq!(std::fs::read(&legacy).unwrap(), before);
        // Next start, with a keystore that works: migrated.
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        assert_eq!(s.status().sessions, 2);
        assert!(!legacy.exists());
    }

    #[test]
    fn export_then_import_on_another_machine() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let src = Storage::open_with(a.path(), keys_in(a.path()), None);
        src.save_layout("alpha", &layout()).unwrap();
        src.save_replay("alpha", &replay()).unwrap();
        src.save_layout("beta", &layout()).unwrap();
        let file = a.path().join("move.plystate");
        let pass = b"correct horse battery";
        assert!(src.export(&file, b"short").is_err(), "a short passphrase");
        src.export(&file, pass).unwrap();
        assert_eq!(mode(&file), 0o600);
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3") && !contains(&bytes, FAKE_SECRET));
        assert!(src.export(&file, pass).is_err(), "overwrote an export");

        let dst = Storage::open_with(b.path(), keys_in(b.path()), None);
        dst.save_layout("local", &layout()).unwrap();
        let before = dst.list_session_names().unwrap();
        // The wrong passphrase: refused, and nothing changes.
        let e = dst.import(&file, b"wrong horse battery", true).unwrap_err();
        assert!(format!("{e:#}").contains("wrong passphrase"), "{e:#}");
        assert_eq!(dst.list_session_names().unwrap(), before);
        // A state with sessions in it: only with --replace.
        let e = dst.import(&file, pass, false).unwrap_err();
        assert!(format!("{e:#}").contains("--replace"), "{e:#}");
        let line = dst.import(&file, pass, true).unwrap();
        assert!(
            line.contains("imported 2 sessions") && line.contains("kept in"),
            "{line}"
        );
        assert_eq!(dst.list_session_names().unwrap(), ["alpha", "beta"]);
        assert_eq!(
            dst.load_replay("alpha").unwrap().unwrap().panes[&PaneId(1)],
            FAKE_SECRET
        );
        // The state it replaced is kept, encrypted under this machine's key.
        let bak = std::fs::read_dir(b.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().contains(".bak-"))
            .expect("a backup");
        assert!(!std::fs::read(&bak).unwrap().starts_with(b"SQLite format 3"));
        let key = dst.inner.lock().unwrap().key.clone().unwrap();
        assert_eq!(count(&open_db(&bak, &key).unwrap(), "layouts").unwrap(), 1);
    }

    #[test]
    fn a_debug_build_never_seals_to_the_users_recovery_key() {
        let env = |k: &str| match k {
            "DHISHUMB_RECOVERY_PUB" => Some("age1real".to_string()),
            "HOME" => Some("/Users/someone".to_string()),
            _ => None,
        };
        assert_eq!(recovery_pub_source(true, env), None);
        assert_eq!(
            recovery_pub_source(true, |k| (k == "PLY_TEST_RECOVERY_PUB")
                .then(|| "age1test".to_string())),
            Some("age1test".to_string())
        );
        // A release build: the variable, else the file in the root.
        assert_eq!(
            recovery_pub_source(false, env),
            Some("age1real".to_string())
        );
        assert_eq!(
            recovery_pub_source(false, |k| (k == "HOME").then(|| "/h".to_string())),
            Some("/h/.klugutils/recovery.pub".to_string())
        );
    }

    #[test]
    fn a_release_build_reads_klugutils_recovery_pub_never_the_old_one() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().to_string_lossy().into_owned();
        let env = |k: &str| (k == "HOME").then(|| h.clone());
        let new = home.path().join(".klugutils/recovery.pub");
        // Only the old file there: still the new path.
        let old = home.path().join(".config/dhishumb/recovery.pub");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "age1old\n").unwrap();
        assert_eq!(
            recovery_pub_source(false, env),
            Some(new.to_string_lossy().into_owned())
        );
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "age1x\n").unwrap();
        assert_eq!(
            recovery_pub_source(false, env),
            Some(new.to_string_lossy().into_owned())
        );
        // The variable still comes first, and a debug build still reads
        // only its test variable.
        let with_var = |k: &str| match k {
            "DHISHUMB_RECOVERY_PUB" => Some("age1var".to_string()),
            _ => env(k),
        };
        assert_eq!(
            recovery_pub_source(false, with_var),
            Some("age1var".to_string())
        );
        assert_eq!(recovery_pub_source(true, env), None);
    }

    #[test]
    fn the_recovery_key_opens_the_state_on_another_machine() {
        let a = tempfile::tempdir().unwrap();
        let id = age::x25519::Identity::generate();
        let pubfile = a.path().join("recovery.pub");
        std::fs::write(&pubfile, format!("{}\n", id.to_public())).unwrap();
        let src = Storage::open_with(
            a.path(),
            keys_in(a.path()),
            Some(pubfile.to_string_lossy().into_owned()),
        );
        src.save_layout("alpha", &layout()).unwrap();
        let st = src.status();
        assert_eq!(st.recovery, "sealed", "{st:?}");
        assert_eq!(
            st.sealed_to.as_deref(),
            Some(id.to_public().to_string().as_str())
        );
        assert_eq!(mode(&a.path().join(RECOVERY_BLOB)), 0o600);
        drop(src);

        // A new recipient: stale until the next open seals to it.
        let id2 = age::x25519::Identity::generate();
        std::fs::write(&pubfile, format!("{}\n", id2.to_public())).unwrap();
        let opts = Some(pubfile.to_string_lossy().into_owned());
        let probe = Storage::open_with(
            a.path(),
            Keystore::Dir(a.path().join("nokeys")),
            opts.clone(),
        );
        assert_eq!(probe.status().recovery, "stale");
        drop(probe);
        let src = Storage::open_with(a.path(), keys_in(a.path()), opts.clone());
        assert_eq!(src.status().recovery, "sealed");
        drop(src);

        // The new machine: the files, but not the keychain.
        let b = tempfile::tempdir().unwrap();
        for f in [DB_FILE, RECOVERY_BLOB, RECOVERY_SEALED_TO] {
            std::fs::copy(a.path().join(f), b.path().join(f)).unwrap();
        }
        let dst = Storage::open_with(b.path(), keys_in(b.path()), opts);
        assert_eq!(dst.status().state, "locked");
        let blob = std::fs::read(b.path().join(RECOVERY_BLOB)).unwrap();
        // The old identity no longer decrypts the blob; the CLI says so.
        assert!(age::decrypt(&id, &blob).is_err());
        let key = Key::from_bytes(&age::decrypt(&id2, &blob).unwrap()).unwrap();
        let e = dst.recover(Key::generate().unwrap()).unwrap_err();
        assert!(format!("{e:#}").contains("doesn't open"), "{e:#}");
        assert_eq!(dst.status().state, "locked");
        let line = dst.recover(key.clone()).unwrap();
        assert!(line.contains("1 sessions"), "{line}");
        assert_eq!(dst.list_session_names().unwrap(), ["alpha"]);
        drop(dst);
        // Stored in this machine's keystore: it opens from there next time.
        let again = Storage::open_with(b.path(), keys_in(b.path()), None);
        assert_eq!(again.status().state, "open");
    }

    #[test]
    fn a_new_version_keeps_a_copy_of_the_state_first() {
        let dir = tempfile::tempdir().unwrap();
        let this = env!("CARGO_PKG_VERSION");
        let bak = dir.path().join(format!("{DB_FILE}.pre-{this}"));
        {
            let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
            s.save_layout("alpha", &layout()).unwrap();
            // What an older build left: another version, or none at all.
            s.with_db((), |c| {
                c.execute("UPDATE meta SET value = '0.0.1' WHERE key = 'version'", [])?;
                Ok(())
            })
            .unwrap();
            assert!(!bak.exists(), "a fresh state has nothing to keep");
        }
        // Two older copies already there, oldest first.
        for (i, v) in ["0.0.1", "0.0.2"].iter().enumerate() {
            let p = dir.path().join(format!("{DB_FILE}.pre-{v}"));
            std::fs::write(&p, "old").unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - i as u64);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        assert_eq!(s.status().state, "open");
        assert!(bak.exists(), "no copy from before this version");
        assert_eq!(mode(&bak), 0o600);
        assert!(!std::fs::read(&bak).unwrap().starts_with(b"SQLite format 3"));
        let key = s.key().unwrap();
        assert_eq!(count(&open_db(&bak, &key).unwrap(), "layouts").unwrap(), 1);
        // The newest two are kept: this one and 0.0.2.
        assert!(!dir.path().join(format!("{DB_FILE}.pre-0.0.1")).exists());
        assert!(dir.path().join(format!("{DB_FILE}.pre-0.0.2")).exists());
        drop(s);
        // Opened again by the same version: no new copy, nothing pruned.
        let before = std::fs::metadata(&bak).unwrap().modified().unwrap();
        let s = Storage::open_with(dir.path(), keys_in(dir.path()), None);
        assert_eq!(s.status().state, "open");
        assert_eq!(std::fs::metadata(&bak).unwrap().modified().unwrap(), before);
    }

    /// Two unlocks at once (two windows): the second finds the state the
    /// first opened. And should an attempt fail with the state open (the
    /// keychain answered no to the second), the state stays open: saving
    /// goes on rather than stopping until the next unlock.
    #[test]
    fn a_failed_open_never_takes_an_open_state_back_to_locked() {
        let dir = tempfile::tempdir().unwrap();
        let keys = dir.path().join("keys");
        {
            let s = scratch(dir.path());
            s.save_layout("alpha", &layout()).unwrap();
        }
        let s = std::sync::Arc::new(Storage::open_with(
            dir.path(),
            Keystore::Dir(keys.clone()),
            None,
        ));
        assert!(s.is_open());
        let both: Vec<_> = (0..2)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || s.unlock())
            })
            .collect();
        for t in both {
            t.join().unwrap().unwrap();
        }
        for e in std::fs::read_dir(&keys).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        assert!(s.resolve(true, None).is_err(), "no key, and yet it opened");
        assert!(s.is_open(), "a failed attempt locked an open state");
        s.save_layout("beta", &layout()).unwrap();
        assert_eq!(s.list_session_names().unwrap(), ["alpha", "beta"]);
    }

    #[test]
    fn check_key_says_whether_this_build_opens_the_state() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            check_key(dir.path(), true)
                .unwrap()
                .contains("nothing to check")
        );
        // Where a debug plyd keeps its keys for this dir.
        let keys = dir.path().join(".test-keystore");
        std::fs::create_dir_all(&keys).unwrap();
        let s = Storage::open_with(dir.path(), Keystore::Dir(keys.clone()), None);
        s.save_layout("alpha", &layout()).unwrap();
        // Quiet or not, a key it can read without asking is enough.
        for may_ask in [true, false] {
            assert!(
                check_key(dir.path(), may_ask)
                    .unwrap()
                    .contains("reads the state key")
            );
        }
        drop(s);
        for e in std::fs::read_dir(&keys).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        for may_ask in [true, false] {
            let e = check_key(dir.path(), may_ask).unwrap_err();
            assert!(format!("{e:#}").contains("no key"), "{e:#}");
        }
        assert!(
            !keys.read_dir().unwrap().any(|_| true),
            "check_key made a key"
        );
    }

    fn hrow(ts: u64, cwd: &str, cmd: &str, exit: i32) -> HistoryRow {
        HistoryRow {
            ts,
            session: "s".into(),
            cwd: cwd.into(),
            dest: None,
            cmd: cmd.into(),
            exit: Some(exit),
        }
    }

    fn history_count(s: &Storage) -> usize {
        s.with_db(0, |c| count(c, "history")).unwrap()
    }

    /// Retention: a flush that takes the table past `HISTORY_KEEP` drops
    /// the oldest rows and nothing else.
    #[test]
    fn history_keeps_the_newest_50000() {
        let dir = tempfile::tempdir().unwrap();
        let s = scratch(dir.path());
        let rows: Vec<HistoryRow> = (0..HISTORY_KEEP + 10)
            .map(|i| hrow(i as u64, "/w", &format!("<{i}>"), 0))
            .collect();
        s.append_history(&rows).unwrap();
        assert_eq!(history_count(&s), HISTORY_KEEP);
        let has = |cmd: &str| !s.query_history(cmd, 1).unwrap().is_empty();
        assert!(!has("<0>") && !has("<9>"), "the oldest went");
        assert!(has("<10>") && has(&format!("<{}>", HISTORY_KEEP + 9)));
        // Every later flush trims again.
        s.append_history(&[hrow(1 << 40, "/w", "newest", 0)])
            .unwrap();
        assert_eq!(history_count(&s), HISTORY_KEEP);
        assert!(!has("<10>") && has("<11>") && has("newest"));
    }

    /// Commands come back newest first, one row per distinct line (its
    /// latest run), filtered by a case-blind substring, capped.
    #[test]
    fn history_query_is_newest_first_and_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let s = scratch(dir.path());
        assert!(s.query_history("", 10).unwrap().is_empty());
        s.append_history(&[
            hrow(1, "/a", "git status", 0),
            hrow(2, "/b", "make", 2),
            hrow(3, "/c", "git status", 1),
            hrow(4, "/a", "ls", 0),
        ])
        .unwrap();
        let got = s.query_history("", 10).unwrap();
        let brief: Vec<_> = got
            .iter()
            .map(|i| (i.cmd.as_str(), i.cwd.as_str(), i.exit))
            .collect();
        assert_eq!(
            brief,
            [
                ("ls", "/a", Some(0)),
                ("git status", "/c", Some(1)),
                ("make", "/b", Some(2)),
            ]
        );
        let git: Vec<_> = s.query_history("GIT", 10).unwrap();
        assert_eq!(git.len(), 1);
        assert_eq!(git[0].ts, 3);
        assert_eq!(s.query_history("", 2).unwrap().len(), 2);
        // `%` and `_` are text, not LIKE wildcards.
        assert!(s.query_history("%", 10).unwrap().is_empty());
        s.clear_history().unwrap();
        assert!(s.query_history("", 10).unwrap().is_empty());
    }

    /// zoxide's buckets: a dir used often but long ago loses to one used
    /// a little this hour; a `cd` destination counts as a visit; a dir
    /// that is gone is left out.
    #[test]
    fn dirs_rank_by_frecency_and_skip_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = scratch(dir.path());
        let now = 10 * 7 * 24 * 3600;
        let week = 7 * 24 * 3600;
        let mut rows: Vec<HistoryRow> = (0..10)
            .map(|i| hrow(now - 2 * week + i, "/old", "x", 0))
            .collect();
        rows.push(hrow(now - 60, "/hot", "x", 0));
        rows.push(hrow(now - 50, "/hot", "y", 0));
        rows.push(hrow(now - 3 * 3600, "/day", "x", 0));
        rows.push(HistoryRow {
            dest: Some("/went".into()),
            ..hrow(now - 30, "/hot", "cd /went", 0)
        });
        rows.push(hrow(now - 20, "/gone", "x", 0));
        rows.push(hrow(now - 10, "", "x", 0));
        s.append_history(&rows).unwrap();
        let dirs = |q: &str| -> Vec<String> {
            s.query_dirs(q, 10, now, |d| d != "/gone")
                .unwrap()
                .into_iter()
                .map(|i| i.cwd)
                .collect()
        };
        // /hot: 3 × 4 = 12; /went: 1 × 4; /old: 10 × ¼ = 2.5; /day: 1 × 2.
        assert_eq!(dirs(""), ["/hot", "/went", "/old", "/day"]);
        assert_eq!(dirs("O"), ["/hot", "/old"]);
        let top = s.query_dirs("", 1, now, |_| true).unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!((top[0].cwd.as_str(), top[0].ts), ("/hot", now - 30));
    }

    /// History is state: an export carries it. `--replace` takes the
    /// export's in place of this state's; into a state with no sessions it
    /// is merged with the commands already there, in time order.
    #[test]
    fn history_travels_with_an_export() {
        let (a, b, c) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let src = scratch(a.path());
        src.save_layout("alpha", &layout()).unwrap();
        src.append_history(&[hrow(10, "/a", "from export", 0)])
            .unwrap();
        let file = a.path().join("move.plystate");
        let pass = b"correct horse battery";
        src.export(&file, pass).unwrap();

        let fresh = scratch(b.path());
        fresh
            .append_history(&[
                hrow(5, "/b", "older local", 0),
                hrow(20, "/b", "newer local", 0),
            ])
            .unwrap();
        fresh.import(&file, pass, false).unwrap();
        let cmds: Vec<String> = fresh
            .query_history("", 10)
            .unwrap()
            .into_iter()
            .map(|i| i.cmd)
            .collect();
        assert_eq!(cmds, ["newer local", "from export", "older local"]);

        let busy = scratch(c.path());
        busy.save_layout("local", &layout()).unwrap();
        busy.append_history(&[hrow(30, "/c", "mine", 0)]).unwrap();
        busy.import(&file, pass, true).unwrap();
        let cmds: Vec<String> = busy
            .query_history("", 10)
            .unwrap()
            .into_iter()
            .map(|i| i.cmd)
            .collect();
        assert_eq!(cmds, ["from export"]);
    }

    /// The measurement for the history plan: the persist tick's flush of a
    /// 1 000-command burst into a full table (target < 20 ms), and a query
    /// of each kind over 50 000 rows (target < 50 ms). Run with
    /// `cargo test -p ply-daemon --release history_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing; run by hand"]
    fn history_cost() {
        let dir = tempfile::tempdir().unwrap();
        let s = scratch(dir.path());
        let now = 100 * 24 * 3600;
        // 50 000 distinct command lines over 400 directories: the worst
        // case for the distinct-command walk, a realistic spread of dirs.
        let row = |i: usize| HistoryRow {
            ts: now - (HISTORY_KEEP - i) as u64,
            session: "main".into(),
            cwd: format!("/Users/someone/src/project-{}/sub", i % 400),
            dest: i
                .is_multiple_of(20)
                .then(|| format!("/Users/someone/src/project-{}", i % 400)),
            cmd: format!("cargo test -p crate-{i} --no-fail-fast -- some::path::{i}"),
            exit: Some(i.is_multiple_of(7) as i32),
        };
        let base: Vec<HistoryRow> = (0..HISTORY_KEEP - 1000).map(row).collect();
        s.append_history(&base).unwrap();
        let burst: Vec<HistoryRow> = (HISTORY_KEEP - 1000..HISTORY_KEEP).map(row).collect();
        let t = std::time::Instant::now();
        s.append_history(&burst).unwrap();
        let flush = t.elapsed();
        assert_eq!(history_count(&s), HISTORY_KEEP);
        // And once more past the cap, so the trim has work to do.
        let over: Vec<HistoryRow> = (HISTORY_KEEP..HISTORY_KEEP + 1000).map(row).collect();
        let t = std::time::Instant::now();
        s.append_history(&over).unwrap();
        let flush_trim = t.elapsed();

        let time = |f: &dyn Fn() -> usize| {
            let mut best = std::time::Duration::MAX;
            let mut n = 0;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                n = f();
                best = best.min(t.elapsed());
            }
            (best, n)
        };
        let (cmds, n_cmds) = time(&|| s.query_history("", 10_000).unwrap().len());
        let (miss, n_miss) = time(&|| s.query_history("no-such-text", 10_000).unwrap().len());
        let (dirs, n_dirs) = time(&|| {
            s.query_dirs("", 500, now, |d| std::path::Path::new(d).is_dir() || true)
                .unwrap()
                .len()
        });
        println!(
            "history_cost: flush 1000 = {flush:?}, flush 1000 + trim 1000 = {flush_trim:?}, \
             commands (10 000 of 50 000) = {cmds:?} [{n_cmds}], commands full scan, no match \
             = {miss:?} [{n_miss}], dirs (400 dirs, 52 500 visits) = {dirs:?} [{n_dirs}]"
        );
        let ms = std::time::Duration::from_millis;
        assert!(flush < ms(20) && flush_trim < ms(20));
        assert!(cmds < ms(50) && miss < ms(50) && dirs < ms(50));
    }
}
