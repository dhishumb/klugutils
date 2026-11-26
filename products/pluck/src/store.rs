//! The clipboard store: one list of typed items, newest first, plus the
//! secrets' metadata.
//!
//! - `Item { id, kind, captured_at, label, slot, pinned }`, where `Kind` is
//!   text, an image (PNG bytes encrypted in `blobs/<id>.png`) or a list of
//!   files. Pinned items are exempt from eviction; `history_size` counts
//!   the unpinned ones.
//! - Persisted as `items.json` (encrypted, `atomic_write`). The pre-2.7
//!   `permanent.json` + `history.json` pair is converted by `migrate`
//!   (`migrate::legacy_items`), which runs before the store loads.
//! - Capture: the clipboard watcher thread reads files, then text, then
//!   an image (the first one present wins), and `push`es it. The CLI's
//!   `copy` goes through the same `push`.

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clipboard_rs::common::RustImage;
use clipboard_rs::{
    Clipboard, ClipboardContext, ClipboardHandler, ClipboardWatcher, ClipboardWatcherContext,
    ContentFormat,
};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::crypto;
use crate::paths;
use crate::secrets::{self, SecretRef};

pub const ITEMS_FILE: &str = "items.json";

/// Set (to anything non-empty) for a daemon that must not touch the
/// system clipboard or register global hotkeys: no watcher, no clipboard
/// writes. The integration test uses it so a scratch daemon neither
/// records the user's copies nor feeds test data to another running
/// clipboard manager.
pub const ISOLATED_ENV: &str = crate::brand::ISOLATED_ENV;

/// `PLUCK_ISOLATED` set, or `KLUG_SCRATCH=1` (a scratch `HOME` install
/// must never take the user's hotkeys or clipboard, 3.34.0).
pub fn isolated() -> bool {
    static ISO: OnceLock<bool> = OnceLock::new();
    *ISO.get_or_init(|| {
        std::env::var_os(ISOLATED_ENV).is_some_and(|v| !v.is_empty())
            || crate::paths::klug_scratch()
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// `Arc<str>` so the many clones the UI makes per render (snapshot,
    /// filter list, closures) copy a pointer, not the text, and `==`
    /// short-circuits on pointer equality.
    Text(Arc<str>),
    /// PNG bytes live encrypted at `png`, relative to the data dir
    /// (`blobs/<id>.png`), so the data dir can move without rewriting
    /// items. `len`/`hash` (64-bit `DefaultHasher` over the PNG bytes) are
    /// the dedupe key.
    Image {
        w: u32,
        h: u32,
        png: PathBuf,
        len: u64,
        hash: u64,
    },
    /// Absolute paths, pasted back as file URLs.
    Files(Vec<PathBuf>),
}

impl Kind {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Kind::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Images and files: the panel's MEDIA tab; text has its own.
    pub fn is_media(&self) -> bool {
        !matches!(self, Kind::Text(_))
    }

    /// Same content as far as dedupe is concerned: text by content,
    /// images by (byte length, hash), files by the path list.
    fn same_content(&self, other: &Kind) -> bool {
        match (self, other) {
            (Kind::Text(a), Kind::Text(b)) => a == b,
            (
                Kind::Image {
                    len: l1, hash: h1, ..
                },
                Kind::Image {
                    len: l2, hash: h2, ..
                },
            ) => l1 == l2 && h1 == h2,
            (Kind::Files(a), Kind::Files(b)) => a == b,
            _ => false,
        }
    }
}

/// File basenames, for previews and search.
pub fn basenames(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string_lossy().into_owned())
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub captured_at: SystemTime,
    /// Optional short name (⌘L). Shown before the preview and searchable.
    #[serde(default)]
    pub label: Option<String>,
    /// Explicit slot hotkey (1–9) assigned with ⌘N. See `Snapshot::nth`.
    #[serde(default)]
    pub slot: Option<u8>,
    /// Exempt from eviction; listed on the Pinned tab.
    #[serde(default)]
    pub pinned: bool,
}

/// What arrives from the clipboard or `pluck copy`, before it is an item.
#[derive(Clone, Debug)]
pub enum Payload {
    Text(String),
    Image(Vec<u8>),
    Files(Vec<PathBuf>),
}

/// What the watcher compares a clipboard change against to skip our own
/// writes (`suppress_capture_of`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fingerprint {
    Text(String),
    Image { len: u64, hash: u64 },
    Files(Vec<PathBuf>),
}

impl Fingerprint {
    pub fn of_png(png: &[u8]) -> Fingerprint {
        let (len, hash) = image_key(png);
        Fingerprint::Image { len, hash }
    }

    fn of_payload(p: &Payload) -> Fingerprint {
        match p {
            Payload::Text(t) => Fingerprint::Text(t.clone()),
            Payload::Image(png) => Fingerprint::of_png(png),
            Payload::Files(f) => Fingerprint::Files(f.clone()),
        }
    }
}

/// (length, 64-bit hash) of image bytes: the image dedupe key.
/// `DefaultHasher::new()` is deterministic within a build; if a future
/// Rust changes it, an old image copied again is stored once more, which
/// is harmless.
pub fn image_key(bytes: &[u8]) -> (u64, u64) {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    (bytes.len() as u64, h.finish())
}

#[derive(Default)]
struct State {
    items: Vec<Item>,
    secrets: Vec<SecretRef>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Newest first; pinned and unpinned interleaved.
    pub items: Vec<Item>,
    pub secrets: Vec<SecretRef>,
}

#[derive(Clone, Debug)]
pub enum SlotItem {
    Item(Item),
    Secret(SecretRef),
}

impl Snapshot {
    pub fn pinned(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.pinned)
    }

    pub fn unpinned(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| !i.pinned)
    }

    /// The item behind slot hotkey `idx + 1`. An item explicitly assigned
    /// to that slot wins; otherwise the slot falls back to position:
    /// pinned items (in list order), then unpinned items, then secrets.
    pub fn nth(&self, idx: usize) -> Option<SlotItem> {
        let slot = u8::try_from(idx + 1).ok();
        if let Some(e) = self
            .pinned()
            .chain(self.unpinned())
            .find(|e| e.slot.is_some() && e.slot == slot)
        {
            return Some(SlotItem::Item(e.clone()));
        }
        if let Some(r) = self
            .secrets
            .iter()
            .find(|r| r.slot.is_some() && r.slot == slot)
        {
            return Some(SlotItem::Secret(r.clone()));
        }
        let n = self.items.len();
        if idx < n {
            self.pinned()
                .chain(self.unpinned())
                .nth(idx)
                .cloned()
                .map(SlotItem::Item)
        } else {
            self.secrets.get(idx - n).cloned().map(SlotItem::Secret)
        }
    }
}

static STATE: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
/// A clipboard payload the watcher must *not* record the next time it
/// sees it. Set right before we write to the system clipboard ourselves
/// (a secret, the pre-paste text put back afterwards, a `pluck copy`,
/// a pasted image or file list).
static SUPPRESS: Mutex<Option<Fingerprint>> = Mutex::new(None);

/// Don't record `fp` when it next appears on the clipboard.
pub fn suppress_capture_of(fp: Fingerprint) {
    *lock(&SUPPRESS) = Some(fp);
}

/// Whether the capture would skip `text` now as our own write (tests:
/// a secret never reaches history).
#[cfg(test)]
pub fn capture_skips_text(text: &str) -> bool {
    lock(&SUPPRESS).as_ref() == Some(&Fingerprint::Text(text.to_string()))
}

fn take_suppressed_if(fp: &Fingerprint) -> bool {
    let mut g = lock(&SUPPRESS);
    if g.as_ref() == Some(fp) {
        *g = None;
        true
    } else {
        false
    }
}

/// Lock `m`, recovering from poison. A thread that panicked while holding
/// the store lock leaves the data as it was at the panic — every mutation
/// here is a few in-memory steps — and that last state is far better than
/// every later `lock().unwrap()` panicking in turn, which would stop capture
/// for good while the popup kept showing stale history.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| {
        say!("recovered a poisoned lock; continuing with the last good state");
        m.clear_poison();
        poisoned.into_inner()
    })
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Clipboard changes the watcher has handed to `push` since start, for
/// the heartbeat: a count that stops moving while you copy means capture
/// has stalled.
static CAPTURES: AtomicU64 = AtomicU64::new(0);
/// How often the heartbeat line is logged.
const HEARTBEAT: Duration = Duration::from_secs(10 * 60);
/// Pause before rebuilding a clipboard watcher that stopped or failed.
const WATCHER_RESTART_DELAY: Duration = Duration::from_secs(1);
/// Bumped on every mutation of `State`. The UI polls this (one atomic
/// load) and only takes a full `snapshot()` when it has changed.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn bump_generation() {
    GENERATION.fetch_add(1, Ordering::Release);
}

pub fn snapshot() -> Snapshot {
    let s = lock(state());
    Snapshot {
        items: s.items.clone(),
        secrets: s.secrets.clone(),
    }
}

/// The item at position `index` of the list (newest first, as
/// `pluck ls` numbers it).
pub fn by_index(index: usize) -> Option<Item> {
    lock(state()).items.get(index).cloned()
}

/// `(items, pinned, secrets)` counts for `pluck status`.
/// Item counts by panel tab (plus the total), for sizing the panel before
/// its first frame and for `pluck status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub items: usize,
    pub text: usize,
    pub media: usize,
    pub pinned: usize,
    pub secrets: usize,
}

pub fn counts() -> Counts {
    let s = lock(state());
    let media = s.items.iter().filter(|i| i.kind.is_media()).count();
    Counts {
        items: s.items.len(),
        text: s.items.len() - media,
        media,
        pinned: s.items.iter().filter(|i| i.pinned).count(),
        secrets: s.secrets.len(),
    }
}

fn state() -> &'static Arc<Mutex<State>> {
    STATE.get_or_init(|| Arc::new(Mutex::new(State::default())))
}

fn advance_next_id(max_id: u64) {
    NEXT_ID.fetch_max(max_id + 1, Ordering::Relaxed);
}

/// Load the store and start the clipboard watcher and heartbeat threads.
pub fn start_capture() {
    let cfg = config::get();
    let mut items = load_items().unwrap_or_default();
    if !cfg.persist_history {
        // Only pinned items are kept on disk in this mode; an older file
        // may still hold history.
        items.retain(|i| i.pinned);
    }
    // Drop anything over the size cap too, so lowering the cap (or
    // upgrading from a version without one) frees memory on restart.
    items.retain(|i| {
        i.pinned
            || i.kind
                .as_text()
                .is_none_or(|t| t.len() <= cfg.max_entry_bytes)
    });
    let evicted = evict(&mut items, cfg.history_size);
    drop(evicted); // their blobs go with the orphan sweep below
    advance_next_id(items.iter().map(|e| e.id).max().unwrap_or(0));
    let secret_refs = secrets::load_metadata();
    advance_next_id(secret_refs.iter().map(|s| s.id).max().unwrap_or(0));
    let open = crypto::available();
    if open {
        sweep_orphan_blobs(&items);
    } else {
        say!("store: closed, no key: nothing is read, moved, swept or written");
    }
    say!(
        "store: {} items ({} pinned), {} secrets loaded",
        items.len(),
        items.iter().filter(|i| i.pinned).count(),
        secret_refs.len()
    );
    {
        let mut s = lock(state());
        s.items = items;
        s.secrets = secret_refs;
    }
    if open {
        save_items();
    }
    bump_generation();

    if isolated() {
        say!("{ISOLATED_ENV} is set; not watching the system clipboard");
    } else {
        std::thread::Builder::new()
            .name("clipboard-watch".into())
            .spawn(supervise_watcher)
            .expect("spawn clipboard watcher");
    }
    std::thread::Builder::new()
        .name("heartbeat".into())
        .spawn(heartbeat)
        .expect("spawn heartbeat");
}

/// The capture thread. `start_watch` is meant to run forever; if it ever
/// returns (or the watcher cannot be built), log it and build a new one a
/// second later instead of letting capture end silently.
fn supervise_watcher() {
    capture_current();
    loop {
        match ClipboardWatcherContext::<Handler>::new() {
            Ok(mut watcher) => {
                watcher.add_handler(Handler);
                say!("clipboard watcher started");
                watcher.start_watch();
                say!("clipboard watcher stopped; restarting");
            }
            Err(e) => {
                say!("clipboard watcher init failed: {e:?}; retrying");
            }
        }
        std::thread::sleep(WATCHER_RESTART_DELAY);
    }
}

fn heartbeat() {
    loop {
        std::thread::sleep(HEARTBEAT);
        let items = lock(state()).items.len();
        let captures = CAPTURES.load(Ordering::Relaxed);
        say!("heartbeat items={items} captures={captures}");
    }
}

struct Handler;

impl ClipboardHandler for Handler {
    fn on_clipboard_change(&mut self) {
        capture_current();
    }
}

/// Record whatever is on the system clipboard now.
fn capture_current() {
    let read = crate::paste::with_clipboard(|ctx| {
        if is_sensitive_payload(ctx) {
            say!("skipped sensitive clipboard payload");
            return None;
        }
        if config::get().capture_paused {
            return None;
        }
        read_clipboard(ctx)
    });
    let Ok(Some(payload)) = read else {
        return;
    };
    CAPTURES.fetch_add(1, Ordering::Relaxed);
    if take_suppressed_if(&Fingerprint::of_payload(&payload)) {
        say!("skipped our own clipboard write");
        return;
    }
    if let Err(e) = push(payload, false) {
        say!("not captured: {e}");
    }
}

/// Read the clipboard in capture priority order (see `pick_payload`).
fn read_clipboard(ctx: &ClipboardContext) -> Option<Payload> {
    pick_payload(
        || {
            if !ctx.has(ContentFormat::Files) {
                return None;
            }
            ctx.get_files()
                .ok()
                .map(|f| f.into_iter().map(PathBuf::from).collect())
        },
        || ctx.get_text().ok(),
        || {
            if !ctx.has(ContentFormat::Image) {
                return None;
            }
            match ctx.get_image().and_then(|img| img.to_png()) {
                Ok(png) => Some(png.get_bytes().to_vec()),
                Err(e) => {
                    say!("clipboard image unreadable ({e})");
                    None
                }
            }
        },
    )
}

/// Capture priority: files, then text, then an image; each reader runs
/// only if everything before it came back empty. Finder puts the file's
/// icon and name on the clipboard next to the file URL, so files must
/// win. Text wins over an image because Excel, Keynote and browsers put a
/// rendered picture next to copied text and the text is what the user
/// wants; an image is recorded only when the payload has no text.
fn pick_payload(
    files: impl FnOnce() -> Option<Vec<PathBuf>>,
    text: impl FnOnce() -> Option<String>,
    image: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Payload> {
    if let Some(f) = files().filter(|f| !f.is_empty()) {
        return Some(Payload::Files(f));
    }
    if let Some(t) = text().filter(|t| !t.is_empty()) {
        return Some(Payload::Text(t));
    }
    image().filter(|png| !png.is_empty()).map(Payload::Image)
}

/// The pasteboard type `paste::copy_text(_, false)` adds next to the
/// text: the capture never records such a payload, whatever
/// `skip_sensitive_clipboard` says (a Settings process cannot reach the
/// daemon's in-memory suppression).
pub const NO_HISTORY_TYPE: &str = "dev.dhishumb.pluck.no-history";

/// Returns true if the current clipboard advertises a UTI signalling that the
/// payload is sensitive (password managers / keychain tooling set these). Best
/// described at <https://nspasteboard.org>.
fn is_sensitive_payload(ctx: &ClipboardContext) -> bool {
    let Ok(formats) = ctx.available_formats() else {
        return false;
    };
    let skip = config::get().skip_sensitive_clipboard;
    formats.iter().any(|f| is_sensitive_type(f, skip))
}

/// Whether a payload with pasteboard type `t` is kept out of history:
/// Pluck's own "keep out of history" marker (`paste::SECRET_TYPES`, from
/// any Pluck process) always; with `skip_sensitive` (the
/// `skip_sensitive_clipboard` setting) the types password managers mark
/// theirs with too.
pub fn is_sensitive_type(t: &str, skip_sensitive: bool) -> bool {
    t == NO_HISTORY_TYPE
        || (skip_sensitive
            && matches!(
                t,
                "org.nspasteboard.ConcealedType"
                    | "org.nspasteboard.TransientType"
                    | "org.nspasteboard.AutoGeneratedType"
                    | "com.agilebits.onepassword.concealed"
                    | "com.apple.is-sensitive"
                    // KDE's and KeePassXC's mark on X11 (3.38.0).
                    | "x-kde-passwordManagerHint"
            ))
}

/// `text` with leading/trailing line breaks removed when the
/// `trim_newlines` setting is on; otherwise unchanged.
pub fn tidy(text: String) -> String {
    if !config::get().trim_newlines {
        return text;
    }
    let t = text.trim_matches(['\n', '\r']);
    if t.len() == text.len() {
        text
    } else {
        t.to_string()
    }
}

/// Add `payload` to the store (or move its duplicate to the front) and
/// return the id of the item that now holds it. `explicit` is a
/// `pluck copy`: it is stored even while capture is paused.
pub fn push(payload: Payload, explicit: bool) -> Result<u64, String> {
    let cfg = config::get();
    if !explicit && cfg.capture_paused {
        return Err("capture is paused".into());
    }
    let cap = cfg.history_size;
    let mut written_blob = None;
    let kind = match payload {
        Payload::Text(text) => {
            let text = tidy(text);
            if text.is_empty() {
                return Err("empty text".into());
            }
            if text.len() > cfg.max_entry_bytes {
                return Err(format!(
                    "{} byte text is over max_entry_bytes ({})",
                    text.len(),
                    cfg.max_entry_bytes
                ));
            }
            Kind::Text(Arc::from(text))
        }
        Payload::Files(files) => {
            if files.is_empty() {
                return Err("empty file list".into());
            }
            Kind::Files(files)
        }
        Payload::Image(png) => {
            if png.len() > cfg.max_image_bytes {
                return Err(format!(
                    "{} byte image is over max_image_bytes ({})",
                    png.len(),
                    cfg.max_image_bytes
                ));
            }
            let (w, h) = png_dimensions(&png)?;
            let (len, hash) = image_key(&png);
            let probe = Kind::Image {
                w,
                h,
                png: PathBuf::new(),
                len,
                hash,
            };
            // A duplicate needs no blob: settle it under one lock, so the
            // blob-less probe can never be inserted as a new item.
            {
                let mut s = lock(state());
                if s.items.iter().any(|i| i.kind.same_content(&probe)) {
                    let out = insert(&mut s.items, probe, cap, || {
                        NEXT_ID.fetch_add(1, Ordering::Relaxed)
                    });
                    drop(s);
                    debug_assert!(!out.new);
                    return Ok(settle(out));
                }
            }
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let rel = write_blob(id, &png)?;
            written_blob = Some((id, rel.clone()));
            Kind::Image {
                w,
                h,
                png: rel,
                len,
                hash,
            }
        }
    };
    let preset_id = written_blob.as_ref().map(|(id, _)| *id);
    let mut s = lock(state());
    let out = insert(&mut s.items, kind, cap, || {
        preset_id.unwrap_or_else(|| NEXT_ID.fetch_add(1, Ordering::Relaxed))
    });
    drop(s);
    if let Some((_, rel)) = written_blob
        && !out.new
    {
        // Lost a race with an identical image; keep the existing blob.
        remove_blob(&rel);
    }
    Ok(settle(out))
}

/// After an `insert`: delete evicted blobs, publish and save the change.
/// Returns the id now holding the content.
fn settle(out: Outcome) -> u64 {
    remove_blobs(&out.evicted);
    if out.changed {
        bump_generation();
        save_items();
    }
    out.id
}

/// Move `id` to the front (newest) of the list, e.g. after pasting it.
pub fn touch(id: u64) {
    let mut s = lock(state());
    let Some(idx) = s.items.iter().position(|i| i.id == id) else {
        return;
    };
    if idx == 0 {
        return;
    }
    let mut it = s.items.remove(idx);
    it.captured_at = SystemTime::now();
    s.items.insert(0, it);
    drop(s);
    bump_generation();
    save_items();
}

/// Result of `insert`.
#[derive(Debug)]
struct Outcome {
    /// The list changed (new item or a move to the front).
    changed: bool,
    /// The item now holding the content.
    id: u64,
    /// A new item was created (with an id from `new_id`).
    new: bool,
    /// Items evicted by the cap; their blobs must be removed.
    evicted: Vec<Item>,
}

/// Insert `kind` at the front of `items`, enforcing `cap` on the unpinned
/// items. Pure so it can be unit-tested without the global state.
///
/// - Same content as a pinned item → no-op (it's already one keystroke
///   away, and duplicating it would only cost memory).
/// - Same content as the newest item → no-op.
/// - Same content deeper in the list → moved to the front with a fresh
///   timestamp, keeping its id. This is what stops "copy A, copy B, copy
///   A" from accumulating duplicates until the cap evicts them.
/// - Otherwise → new item with an id from `new_id`.
fn insert(items: &mut Vec<Item>, kind: Kind, cap: usize, new_id: impl FnOnce() -> u64) -> Outcome {
    if let Some(p) = items
        .iter()
        .find(|i| i.pinned && i.kind.same_content(&kind))
    {
        return Outcome {
            changed: false,
            id: p.id,
            new: false,
            evicted: Vec::new(),
        };
    }
    let (id, new) = match items.iter().position(|i| i.kind.same_content(&kind)) {
        Some(0) => {
            return Outcome {
                changed: false,
                id: items[0].id,
                new: false,
                evicted: Vec::new(),
            };
        }
        Some(idx) => {
            let mut it = items.remove(idx);
            it.captured_at = SystemTime::now();
            let id = it.id;
            items.insert(0, it);
            (id, false)
        }
        None => {
            let id = new_id();
            items.insert(
                0,
                Item {
                    id,
                    kind,
                    captured_at: SystemTime::now(),
                    label: None,
                    slot: None,
                    pinned: false,
                },
            );
            (id, true)
        }
    };
    let evicted = evict(items, cap);
    Outcome {
        changed: true,
        id,
        new,
        evicted,
    }
}

/// Remove the oldest unpinned items until at most `cap` (at least 1)
/// remain. Pinned items are never evicted.
fn evict(items: &mut Vec<Item>, cap: usize) -> Vec<Item> {
    let cap = cap.max(1);
    let mut unpinned = items.iter().filter(|i| !i.pinned).count();
    let mut out = Vec::new();
    while unpinned > cap {
        let Some(idx) = items.iter().rposition(|i| !i.pinned) else {
            break;
        };
        out.push(items.remove(idx));
        unpinned -= 1;
    }
    out
}

/// `history_size` changed (Settings → `Reload`): evict down to the new
/// cap now rather than at the next capture.
pub fn apply_history_cap() {
    let cap = config::get().history_size;
    let mut s = lock(state());
    let evicted = evict(&mut s.items, cap);
    drop(s);
    if evicted.is_empty() {
        return;
    }
    remove_blobs(&evicted);
    bump_generation();
    save_items();
    say!("history size {cap}: evicted {} item(s)", evicted.len());
}

/// Flip `id`'s pinned flag in place. Unpinning can push the unpinned count
/// over the cap, which evicts the oldest unpinned item. Returns the new
/// pinned state, or None if the id wasn't found.
pub fn toggle_pin(id: u64) -> Option<bool> {
    let cap = config::get().history_size;
    let mut s = lock(state());
    let it = s.items.iter_mut().find(|i| i.id == id)?;
    it.pinned = !it.pinned;
    let pinned = it.pinned;
    let evicted = evict(&mut s.items, cap);
    drop(s);
    remove_blobs(&evicted);
    bump_generation();
    save_items();
    say!("{} #{id}", if pinned { "pinned" } else { "unpinned" });
    Some(pinned)
}

/// Convert a text item into a secret. Stores the value in the OS keychain
/// and removes the item from memory + items.json. Returns true on success.
pub fn save_as_secret(id: u64, label: String) -> bool {
    let value = {
        let s = lock(state());
        match s.items.iter().find(|i| i.id == id).map(|i| &i.kind) {
            Some(Kind::Text(t)) => t.clone(),
            Some(_) => {
                say!("only text items can become secrets");
                return false;
            }
            None => return false,
        }
    };

    // The keychain write happens before the item leaves the list, so a
    // failure loses nothing.
    if let Err(e) = secrets::save(id, &value) {
        say!("secret save failed: {e}");
        return false;
    }

    let mut s = lock(state());
    s.items.retain(|i| i.id != id);
    s.secrets.push(SecretRef {
        id,
        label: label.clone(),
        created_at: SystemTime::now(),
        slot: None,
        service: None,
    });
    let refs = s.secrets.clone();
    drop(s);
    bump_generation();
    secrets::save_metadata(&refs);
    save_items();
    // The value is still sitting in the system clipboard from the copy
    // that captured it. Clear it so it can't be pasted by accident or
    // picked up by another clipboard tool.
    let _ = crate::paste::with_clipboard(|ctx| {
        if ctx.get_text().ok().as_deref() == Some(&*value) {
            match ctx.clear() {
                Ok(()) => say!("cleared secret from the system clipboard"),
                Err(e) => say!("could not clear clipboard: {e:?}"),
            }
        }
    });
    say!("saved secret #{id}");
    true
}

/// Name (or un-name, with `None`) an item.
pub fn set_label(id: u64, label: Option<String>) -> bool {
    let mut s = lock(state());
    let Some(e) = s.items.iter_mut().find(|e| e.id == id) else {
        return false;
    };
    e.label = label
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string());
    drop(s);
    bump_generation();
    save_items();
    say!("labelled #{id}");
    true
}

pub fn rename_secret(id: u64, label: String) -> bool {
    let label = label.trim().to_string();
    if label.is_empty() {
        return false;
    }
    let mut s = lock(state());
    let Some(r) = s.secrets.iter_mut().find(|r| r.id == id) else {
        return false;
    };
    r.label = label;
    let refs = s.secrets.clone();
    drop(s);
    bump_generation();
    secrets::save_metadata(&refs);
    say!("renamed secret #{id}");
    true
}

/// Give `id` (an item or a secret) slot hotkey `slot` (1–9), taking it
/// away from whoever had it. Assigning the slot an item already has clears
/// it. Returns the item's new slot, or None if `id` was not found.
pub fn assign_slot(id: u64, slot: u8) -> Option<Option<u8>> {
    let mut s = lock(state());
    let State {
        items,
        secrets: secret_refs,
    } = &mut *s;
    let result = assign_slot_in(items, secret_refs, id, slot)?;
    let refs = secret_refs.clone();
    drop(s);
    bump_generation();
    save_items();
    secrets::save_metadata(&refs);
    say!("slot {slot} → #{id} ({result:?})");
    Some(result)
}

/// Pure core of `assign_slot`, for tests.
fn assign_slot_in(
    items: &mut [Item],
    secret_refs: &mut [SecretRef],
    id: u64,
    slot: u8,
) -> Option<Option<u8>> {
    let slot = Some(slot);
    let current = items
        .iter()
        .find(|e| e.id == id)
        .map(|e| e.slot)
        .or_else(|| secret_refs.iter().find(|r| r.id == id).map(|r| r.slot))?;
    let new_slot = if current == slot { None } else { slot };
    for e in items.iter_mut() {
        if e.id == id {
            e.slot = new_slot;
        } else if e.slot == slot {
            e.slot = None;
        }
    }
    for r in secret_refs.iter_mut() {
        if r.id == id {
            r.slot = new_slot;
        } else if r.slot == slot {
            r.slot = None;
        }
    }
    Some(new_slot)
}

/// Remove an item (pinned or not) outright, with its image blob.
pub fn delete_entry(id: u64) -> bool {
    let mut s = lock(state());
    let Some(idx) = s.items.iter().position(|e| e.id == id) else {
        return false;
    };
    let gone = s.items.remove(idx);
    drop(s);
    remove_blobs(std::slice::from_ref(&gone));
    bump_generation();
    save_items();
    say!("deleted #{id}");
    true
}

/// Remove every unpinned item (`pluck clear`). Returns how many went.
pub fn clear_unpinned() -> usize {
    let mut s = lock(state());
    let (gone, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut s.items)
        .into_iter()
        .partition(|i| !i.pinned);
    s.items = kept;
    drop(s);
    remove_blobs(&gone);
    bump_generation();
    save_items();
    say!("cleared {} unpinned items", gone.len());
    gone.len()
}

pub fn delete_secret(id: u64) {
    let mut s = lock(state());
    let gone: Vec<SecretRef> = s.secrets.iter().filter(|r| r.id == id).cloned().collect();
    s.secrets.retain(|r| r.id != id);
    let refs = s.secrets.clone();
    drop(s);
    bump_generation();
    secrets::save_metadata(&refs);
    for r in &gone {
        let _ = secrets::delete_from(secrets::service_of(r), id);
    }
    // A ref that was mid-move may have a copy under the current service too.
    let _ = secrets::delete_from(crate::brand::KEYCHAIN_SERVICE, id);
    say!("deleted secret #{id}");
}

/// The value of secret `r` from the keychain. A ref carried over from the
/// pre-3.0 app (`service` set) is read from its old service, and the first
/// successful read moves the value: saved under the current service, the
/// old entry deleted, `service` cleared and `secrets.json` saved. This
/// runs when the user picks the secret, so a keychain prompt the move
/// causes is in front of someone who can answer it; nothing touches the
/// keychain at daemon startup. If the move fails the value keeps being
/// read from the old service.
pub fn fetch_secret(r: &SecretRef) -> Result<String, String> {
    // The caller's copy may predate a move (a panel snapshot); the store's
    // ref is current.
    let current = lock(state())
        .secrets
        .iter()
        .find(|x| x.id == r.id)
        .cloned()
        .unwrap_or_else(|| r.clone());
    let id = current.id;
    let Some(from) = current.service.clone() else {
        return secrets::fetch_from(crate::brand::KEYCHAIN_SERVICE, id);
    };
    let value = match old_value(secrets::fetch_from(&from, id), || {
        secrets::fetch_from(crate::brand::KEYCHAIN_SERVICE, id)
    }) {
        Ok(v) => v,
        Err(done) => return done,
    };
    // The keychain calls run without the store lock: they can wait on a
    // Keychain prompt.
    match settle_secret_move(
        || secrets::save(id, &value),
        || secrets::delete_from(&from, id),
    ) {
        Move::Moved { old_entry_kept } => {
            let mut s = lock(state());
            clear_service(&mut s.secrets, id);
            let refs = s.secrets.clone();
            drop(s);
            bump_generation();
            secrets::save_metadata(&refs);
            say!(
                "secret #{id}: moved from keychain service {from:?} to {:?}{}",
                crate::brand::KEYCHAIN_SERVICE,
                old_entry_kept
                    .map(|e| format!(" (the old entry could not be deleted: {e})"))
                    .unwrap_or_default()
            );
        }
        Move::Kept(e) => say!(
            "secret #{id}: still read from keychain service {from:?} \
             (saving it under {:?} failed: {e})",
            crate::brand::KEYCHAIN_SERVICE
        ),
    }
    Ok(value)
}

/// Move every Secret value still under a pre-3.0 keychain service now,
/// instead of waiting for each to be pasted (`fetch_secret`). For the
/// installer, which deletes the old service's entries once nothing refers
/// to them. Returns (moved, still under an old service). Each move can
/// raise a Keychain prompt, so this runs only on request, never at
/// startup.
pub fn migrate_secrets() -> (usize, usize) {
    let legacy: Vec<SecretRef> = snapshot()
        .secrets
        .into_iter()
        .filter(|r| r.service.is_some())
        .collect();
    let mut moved = 0;
    for r in &legacy {
        if let Err(e) = fetch_secret(r) {
            say!("secret #{}: not moved: {e}", r.id);
        }
    }
    let remaining = snapshot()
        .secrets
        .iter()
        .filter(|r| r.service.is_some())
        .count();
    if remaining < legacy.len() {
        moved = legacy.len() - remaining;
    }
    (moved, remaining)
}

/// Result of `settle_secret_move`.
#[derive(Debug, PartialEq, Eq)]
enum Move {
    /// The value is under the current service; the ref's `service` must
    /// be cleared. The old entry is gone unless deleting it failed (the
    /// error).
    Moved { old_entry_kept: Option<String> },
    /// Saving under the current service failed; the ref keeps naming the
    /// old one.
    Kept(String),
}

/// The order of the lazy keychain move, for tests: `save` the value under
/// the current service; only if that worked, `delete` the old entry. A
/// failed delete leaves a stray old entry, but the value is safe under the
/// new service, so the move still counts.
fn settle_secret_move(
    save: impl FnOnce() -> Result<(), String>,
    delete: impl FnOnce() -> Result<(), String>,
) -> Move {
    if let Err(e) = save() {
        return Move::Kept(e);
    }
    Move::Moved {
        old_entry_kept: delete().err(),
    }
}

/// A pre-3.0 secret's read under its old service: its value (to move), or
/// what `fetch_secret` returns instead. Only when the old item is gone
/// (another paste moved it a moment ago) is the current service asked;
/// after any other failure (a refused or dismissed dialog, a locked
/// keyring) nothing is asked a second time.
fn old_value(
    old: Result<String, String>,
    current: impl FnOnce() -> Result<String, String>,
) -> Result<String, Result<String, String>> {
    match old {
        Ok(v) => Ok(v),
        Err(e) if e == crate::crypto::MISSING_ITEM => Err(current().map_err(|_| e)),
        Err(e) => Err(Err(e)),
    }
}

/// Mark secret `id` as stored under the current service.
fn clear_service(refs: &mut [SecretRef], id: u64) {
    for r in refs.iter_mut().filter(|r| r.id == id) {
        r.service = None;
    }
}

// ───────────────────────── persistence ─────────────────────────

fn items_path() -> Option<PathBuf> {
    paths::file(ITEMS_FILE)
}

fn load_items() -> Option<Vec<Item>> {
    let p = items_path()?;
    if !crypto::available() {
        // No key: the file is left exactly as it is (`crypto` logged why).
        return None;
    }
    let bytes = std::fs::read(&p).ok()?;
    if let Some(items) =
        crypto::decrypt(&bytes).and_then(|plain| serde_json::from_slice(&plain).ok())
    {
        return Some(items);
    }
    // Never overwrite a file we could not read: it may be recoverable
    // (a different .key, a bug in this build). Start empty beside it.
    // Never over an earlier aside copy either: a second one gets a stamp.
    let mut aside = p.with_extension("json.corrupt");
    if aside.exists() {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        aside = p.with_extension(format!("json.corrupt-{secs}"));
    }
    say!(
        "{ITEMS_FILE} could not be decrypted or parsed; moved it to {} and starting empty",
        aside.display()
    );
    let _ = std::fs::rename(&p, &aside);
    None
}

/// Write `items.json`. With `persist_history` off only pinned items are
/// written (what `permanent.json` used to hold).
fn save_items() {
    let Some(p) = items_path() else {
        return;
    };
    let persist = config::get().persist_history;
    let items: Vec<Item> = lock(state())
        .items
        .iter()
        .filter(|i| persist || i.pinned)
        .cloned()
        .collect();
    let Ok(json) = serde_json::to_vec(&items) else {
        say!("failed to serialize items");
        return;
    };
    let Some(blob) = crypto::encrypt(&json) else {
        say!("encrypt failed; refusing to write plaintext items");
        return;
    };
    if let Err(e) = paths::atomic_write(&p, &blob) {
        say!("failed to write {ITEMS_FILE}: {e}");
    }
}

/// "Persist history" was turned off: rewrite items.json with the pinned
/// items only. The in-memory list is untouched.
pub fn clear_persisted_history() {
    save_items();
}

/// Absolute path of an image item's blob.
fn blob_abs(rel: &Path) -> Option<PathBuf> {
    Some(paths::dir()?.join(rel))
}

/// Encrypt `png` into `blobs/<id>.png`; returns the path relative to the
/// data dir.
fn write_blob(id: u64, png: &[u8]) -> Result<PathBuf, String> {
    let dir = paths::blobs_dir().ok_or("no data directory")?;
    let rel = Path::new(paths::BLOBS_DIR).join(format!("{id}.png"));
    let blob = crypto::encrypt(png).ok_or("encrypt failed; refusing to write a plaintext image")?;
    paths::atomic_write(&dir.join(format!("{id}.png")), &blob)
        .map_err(|e| format!("failed to write image blob: {e}"))?;
    Ok(rel)
}

/// The PNG bytes of an image item, decrypted.
pub fn read_blob(kind: &Kind) -> Result<Vec<u8>, String> {
    let Kind::Image { png, .. } = kind else {
        return Err("not an image".into());
    };
    let p = blob_abs(png).ok_or("no data directory")?;
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    crypto::decrypt(&bytes).ok_or_else(|| format!("{}: could not decrypt", p.display()))
}

fn remove_blob(rel: &Path) {
    if let Some(p) = blob_abs(rel)
        && let Err(e) = std::fs::remove_file(&p)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        say!("could not remove {}: {e}", p.display());
    }
}

fn remove_blobs(items: &[Item]) {
    for it in items {
        if let Kind::Image { png, .. } = &it.kind {
            remove_blob(png);
        }
    }
}

/// Delete blobs no item refers to (left by a crash between the blob write
/// and the items.json save, or by evictions while history was not
/// persisted).
fn sweep_orphan_blobs(items: &[Item]) {
    let Some(dir) = paths::blobs_dir() else {
        return;
    };
    let keep: HashSet<PathBuf> = items
        .iter()
        .filter_map(|i| match &i.kind {
            Kind::Image { png, .. } => png.file_name().map(PathBuf::from),
            _ => None,
        })
        .collect();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = PathBuf::from(e.file_name());
        if !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
            say!("removed orphan blob {}", name.display());
        }
    }
}

/// Width and height of a PNG, which also checks that it is one.
pub fn png_dimensions(png: &[u8]) -> Result<(u32, u32), String> {
    image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|e| format!("not a PNG image ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_item(id: u64, text: &str) -> Item {
        Item {
            id,
            kind: Kind::Text(Arc::from(text)),
            captured_at: SystemTime::UNIX_EPOCH,
            label: None,
            slot: None,
            pinned: false,
        }
    }

    fn pinned(mut it: Item) -> Item {
        it.pinned = true;
        it
    }

    fn image(len: u64, hash: u64) -> Kind {
        Kind::Image {
            w: 1,
            h: 1,
            png: PathBuf::from(format!("blobs/{hash}.png")),
            len,
            hash,
        }
    }

    fn text(t: &str) -> Kind {
        Kind::Text(Arc::from(t))
    }

    fn secret(id: u64, label: &str) -> SecretRef {
        SecretRef {
            id,
            label: label.into(),
            created_at: SystemTime::UNIX_EPOCH,
            slot: None,
            service: None,
        }
    }

    fn texts(items: &[Item]) -> Vec<&str> {
        items.iter().filter_map(|e| e.kind.as_text()).collect()
    }

    #[test]
    fn inserts_newest_first_and_evicts_past_cap() {
        let mut h = Vec::new();
        let mut next = 1u64;
        let mut id = || {
            next += 1;
            next
        };
        let mut evicted = Vec::new();
        for t in ["a", "b", "c", "d"] {
            let out = insert(&mut h, text(t), 3, &mut id);
            assert!(out.changed && out.new);
            evicted.extend(out.evicted);
        }
        assert_eq!(texts(&h), ["d", "c", "b"]);
        assert_eq!(texts(&evicted), ["a"]);
    }

    #[test]
    fn eviction_skips_pinned_items() {
        let mut h = vec![pinned(text_item(1, "keep"))];
        for (i, t) in ["a", "b", "c"].into_iter().enumerate() {
            insert(&mut h, text(t), 2, || 10 + i as u64);
        }
        // Two unpinned (the cap) plus the pinned one, which is the oldest.
        assert_eq!(texts(&h), ["c", "b", "keep"]);
        assert!(h[2].pinned);
    }

    #[test]
    fn repeat_of_newest_is_a_noop() {
        let mut h = vec![text_item(1, "a")];
        let out = insert(&mut h, text("a"), 10, || 2);
        assert!(!out.changed);
        assert_eq!(out.id, 1);
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn repeat_deeper_in_history_moves_to_front_keeping_id() {
        let mut h = vec![text_item(3, "c"), text_item(2, "b"), text_item(1, "a")];
        assert!(insert(&mut h, text("a"), 10, || 99).changed);
        assert_eq!(texts(&h), ["a", "c", "b"]);
        assert_eq!(h[0].id, 1, "dedupe must not allocate a new id");
        assert_eq!(h.len(), 3, "dedupe must not grow history");
    }

    #[test]
    fn text_matching_a_pinned_entry_is_not_duplicated() {
        let mut h = vec![text_item(5, "x"), pinned(text_item(7, "pinned"))];
        let out = insert(&mut h, text("pinned"), 10, || 8);
        assert!(!out.changed);
        assert_eq!(out.id, 7);
        assert_eq!(texts(&h), ["x", "pinned"]);
    }

    #[test]
    fn cap_of_zero_is_treated_as_one() {
        let mut h = Vec::new();
        insert(&mut h, text("a"), 0, || 1);
        insert(&mut h, text("b"), 0, || 2);
        assert_eq!(texts(&h), ["b"]);
    }

    #[test]
    fn image_dedupe_is_by_length_and_hash() {
        let mut h = Vec::new();
        assert!(insert(&mut h, image(10, 1), 10, || 1).new);
        assert!(insert(&mut h, image(10, 2), 10, || 2).new, "other hash");
        assert!(insert(&mut h, image(11, 1), 10, || 3).new, "other length");
        let out = insert(&mut h, image(10, 1), 10, || 4);
        assert!(out.changed && !out.new);
        assert_eq!(out.id, 1);
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].id, 1, "moved to the front");
        // The surviving item keeps its own blob path.
        assert!(matches!(&h[0].kind, Kind::Image { png, .. } if png == Path::new("blobs/1.png")));
    }

    #[test]
    fn capture_priority_is_files_then_text_then_image() {
        let files = || Some(vec![PathBuf::from("/a")]);
        let text = || Some("hi".to_string());
        let png = || Some(vec![1u8, 2, 3]);
        let none_f = || None::<Vec<PathBuf>>;
        let none_t = || None::<String>;
        let none_i = || None::<Vec<u8>>;

        assert!(matches!(
            pick_payload(files, text, png),
            Some(Payload::Files(f)) if f == [PathBuf::from("/a")]
        ));
        // Text next to a rendered image (Excel, Keynote, a browser): the
        // text wins, and the image is never even read.
        assert!(matches!(
            pick_payload(none_f, text, || -> Option<Vec<u8>> {
                panic!("image read although text was present")
            }),
            Some(Payload::Text(t)) if t == "hi"
        ));
        // No text: the image.
        assert!(matches!(
            pick_payload(none_f, none_t, png),
            Some(Payload::Image(b)) if b == [1, 2, 3]
        ));
        // Empty readings fall through.
        assert!(matches!(
            pick_payload(|| Some(Vec::new()), || Some(String::new()), png),
            Some(Payload::Image(_))
        ));
        assert!(pick_payload(none_f, none_t, none_i).is_none());
    }

    #[test]
    fn image_key_differs_for_different_bytes() {
        assert_eq!(image_key(b"abc"), image_key(b"abc"));
        assert_ne!(image_key(b"abc").1, image_key(b"abd").1);
        assert_eq!(image_key(b"abcd").0, 4);
    }

    #[test]
    fn files_dedupe_is_by_path_list() {
        let ab = Kind::Files(vec!["/a".into(), "/b".into()]);
        let ba = Kind::Files(vec!["/b".into(), "/a".into()]);
        let mut h = Vec::new();
        assert!(insert(&mut h, ab.clone(), 10, || 1).new);
        assert!(insert(&mut h, ba, 10, || 2).new, "order matters");
        let out = insert(&mut h, ab, 10, || 3);
        assert!(!out.new && out.id == 1);
        assert_eq!(h.len(), 2);
        // Text with the same spelling is a different kind.
        assert!(insert(&mut h, text("/a"), 10, || 4).new);
    }

    #[test]
    fn evicted_items_are_returned_for_blob_cleanup() {
        let mut h = vec![Item {
            kind: image(3, 3),
            ..text_item(1, "")
        }];
        let out = insert(&mut h, text("new"), 1, || 2);
        assert_eq!(out.evicted.len(), 1);
        assert!(matches!(out.evicted[0].kind, Kind::Image { .. }));
    }

    #[test]
    fn snapshot_nth_walks_pinned_then_history_then_secrets() {
        let snap = Snapshot {
            items: vec![text_item(2, "h"), pinned(text_item(1, "p"))],
            secrets: vec![secret(3, "s")],
        };
        assert!(matches!(snap.nth(0), Some(SlotItem::Item(e)) if e.id == 1));
        assert!(matches!(snap.nth(1), Some(SlotItem::Item(e)) if e.id == 2));
        assert!(matches!(snap.nth(2), Some(SlotItem::Secret(s)) if s.id == 3));
        assert!(snap.nth(3).is_none());
    }

    #[test]
    fn explicit_slot_beats_position() {
        let mut snap = Snapshot {
            items: vec![text_item(2, "h"), pinned(text_item(1, "p"))],
            secrets: vec![secret(3, "s")],
        };
        snap.secrets[0].slot = Some(1);
        snap.items[0].slot = Some(3);
        assert!(matches!(snap.nth(0), Some(SlotItem::Secret(s)) if s.id == 3));
        assert!(
            matches!(snap.nth(1), Some(SlotItem::Item(e)) if e.id == 2),
            "slot 2 falls back to position"
        );
        assert!(matches!(snap.nth(2), Some(SlotItem::Item(e)) if e.id == 2));
    }

    #[test]
    fn a_refused_old_read_is_never_followed_by_a_second_one() {
        let asked = std::cell::Cell::new(0);
        let current = || {
            asked.set(asked.get() + 1);
            Ok("moved".to_string())
        };
        // Refused (a dismissed dialog, a locked keyring): no second read.
        let refused = "the login keyring is locked".to_string();
        assert_eq!(old_value(Err(refused.clone()), current), Err(Err(refused)));
        assert_eq!(asked.get(), 0, "asked again after a refusal");
        // The old item is gone (moved by another paste): the current one.
        assert_eq!(
            old_value(Err(crate::crypto::MISSING_ITEM.into()), current),
            Err(Ok("moved".into()))
        );
        assert_eq!(asked.get(), 1);
        // Found: moved by the caller, nothing else read.
        assert_eq!(old_value(Ok("v".into()), current), Ok("v".into()));
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn secret_move_deletes_the_old_entry_only_after_a_save() {
        // Save fails: nothing deleted, the ref keeps its old service.
        let mut deleted = false;
        let out = settle_secret_move(
            || Err("denied".into()),
            || {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(out, Move::Kept("denied".into()));
        assert!(!deleted, "the old entry must not be deleted before a save");

        // Save works: old entry deleted.
        let order = std::cell::RefCell::new(Vec::new());
        let out = settle_secret_move(
            || {
                order.borrow_mut().push("save");
                Ok(())
            },
            || {
                order.borrow_mut().push("delete");
                Ok(())
            },
        );
        assert_eq!(
            out,
            Move::Moved {
                old_entry_kept: None
            }
        );
        assert_eq!(*order.borrow(), ["save", "delete"]);

        // Save works, delete fails: still moved.
        let out = settle_secret_move(|| Ok(()), || Err("busy".into()));
        assert_eq!(
            out,
            Move::Moved {
                old_entry_kept: Some("busy".into())
            }
        );

        // Clearing touches only that ref.
        let mut refs = vec![
            SecretRef {
                service: Some("Old".into()),
                ..secret(4, "token")
            },
            SecretRef {
                service: Some("Old".into()),
                ..secret(5, "other")
            },
        ];
        clear_service(&mut refs, 4);
        assert_eq!(refs[0].service, None);
        assert_eq!(
            secrets::service_of(&refs[0]),
            crate::brand::KEYCHAIN_SERVICE
        );
        assert_eq!(refs[1].service.as_deref(), Some("Old"));
    }

    #[test]
    fn poisoned_store_lock_keeps_last_good_state() {
        {
            let mut s = lock(state());
            s.items.clear();
            s.items.insert(0, text_item(41, "last good"));
        }
        let crashed = std::thread::spawn(|| {
            let _guard = lock(state());
            panic!("simulated panic while holding the store lock");
        })
        .join();
        assert!(crashed.is_err());
        assert!(
            state().is_poisoned(),
            "the panic must have poisoned the lock"
        );

        let snap = snapshot();
        assert_eq!(texts(&snap.items), ["last good"]);
        assert!(!state().is_poisoned(), "recovery clears the poison");
        // And the store keeps working afterwards.
        lock(state()).items.insert(0, text_item(42, "after"));
        assert_eq!(snapshot().items.len(), 2);
    }

    #[test]
    fn assign_slot_moves_and_toggles() {
        let mut items = vec![pinned(text_item(1, "p")), text_item(2, "h")];
        let mut secrets = vec![secret(3, "s")];
        assert_eq!(
            assign_slot_in(&mut items, &mut secrets, 1, 4),
            Some(Some(4))
        );
        assert_eq!(items[0].slot, Some(4));
        // Same slot to a secret steals it.
        assert_eq!(
            assign_slot_in(&mut items, &mut secrets, 3, 4),
            Some(Some(4))
        );
        assert_eq!(items[0].slot, None);
        assert_eq!(secrets[0].slot, Some(4));
        // Assigning the slot it already has clears it.
        assert_eq!(assign_slot_in(&mut items, &mut secrets, 3, 4), Some(None));
        assert_eq!(secrets[0].slot, None);
        assert_eq!(assign_slot_in(&mut items, &mut secrets, 99, 1), None);
    }

    #[test]
    fn png_dimensions_reads_a_real_png_and_rejects_junk() {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(png_dimensions(&png), Ok((3, 2)));
        assert!(png_dimensions(b"not a png").is_err());
    }

    #[test]
    fn item_json_round_trips_every_kind() {
        let items = vec![
            text_item(1, "t"),
            Item {
                kind: image(5, 6),
                ..text_item(2, "")
            },
            pinned(Item {
                kind: Kind::Files(vec!["/x/y".into()]),
                ..text_item(3, "")
            }),
        ];
        let json = serde_json::to_vec(&items).unwrap();
        let back: Vec<Item> = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, items);
    }
}
