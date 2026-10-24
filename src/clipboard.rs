use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use clipboard_rs::{
    Clipboard, ClipboardContext, ClipboardHandler, ClipboardWatcher, ClipboardWatcherContext,
};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::crypto;
use crate::secrets::{self, SecretRef};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    /// `Arc<str>` so the many clones the UI makes per render (snapshot,
    /// filter list, closures, row props) copy a pointer, not the text.
    /// `Arc<str>: Eq` so `==` short-circuits on pointer equality, which
    /// keeps `Snapshot` comparisons cheap too.
    pub text: Arc<str>,
    pub captured_at: SystemTime,
    /// Optional short name (⌘L). Shown before the preview and searchable.
    #[serde(default)]
    pub label: Option<String>,
    /// Explicit slot hotkey (1–9) assigned with ⌘N. See `Snapshot::nth`.
    #[serde(default)]
    pub slot: Option<u8>,
}

#[derive(Default)]
struct State {
    history: VecDeque<Entry>,
    permanent: Vec<Entry>,
    secrets: Vec<SecretRef>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub permanent: Vec<Entry>,
    pub history: Vec<Entry>,
    pub secrets: Vec<SecretRef>,
}

#[derive(Clone, Debug)]
pub enum SlotItem {
    Entry(Entry),
    Secret(SecretRef),
}

impl Snapshot {
    /// The item behind slot hotkey `idx + 1`. An item explicitly assigned
    /// to that slot wins; otherwise the slot falls back to position:
    /// pinned items, then history, then secrets.
    pub fn nth(&self, idx: usize) -> Option<SlotItem> {
        let slot = u8::try_from(idx + 1).ok();
        if let Some(e) = self
            .permanent
            .iter()
            .chain(self.history.iter())
            .find(|e| e.slot.is_some() && e.slot == slot)
        {
            return Some(SlotItem::Entry(e.clone()));
        }
        if let Some(r) = self
            .secrets
            .iter()
            .find(|r| r.slot.is_some() && r.slot == slot)
        {
            return Some(SlotItem::Secret(r.clone()));
        }
        let p = self.permanent.len();
        let h = self.history.len();
        if idx < p {
            Some(SlotItem::Entry(self.permanent[idx].clone()))
        } else if idx < p + h {
            Some(SlotItem::Entry(self.history[idx - p].clone()))
        } else if idx < p + h + self.secrets.len() {
            Some(SlotItem::Secret(self.secrets[idx - p - h].clone()))
        } else {
            None
        }
    }
}

static STATE: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
/// Text the watcher must *not* record the next time it sees it. Set
/// right before we write a secret (or the pre-paste clipboard we put
/// back afterwards) to the system clipboard ourselves.
static SUPPRESS: Mutex<Option<String>> = Mutex::new(None);

/// Don't record `text` when it next appears on the clipboard.
pub fn suppress_capture_of(text: &str) {
    *lock(&SUPPRESS) = Some(text.to_string());
}

fn take_suppressed_if(text: &str) -> bool {
    let mut g = lock(&SUPPRESS);
    if g.as_deref() == Some(text) {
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
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| {
        eprintln!("hoarder: recovered a poisoned lock; continuing with the last good state");
        m.clear_poison();
        poisoned.into_inner()
    })
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Clipboard texts the watcher has handed to `push_text` since start, for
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
        permanent: s.permanent.clone(),
        history: s.history.iter().cloned().collect(),
        secrets: s.secrets.clone(),
    }
}

fn state() -> &'static Arc<Mutex<State>> {
    STATE.get_or_init(|| Arc::new(Mutex::new(State::default())))
}

pub fn start_capture() {
    if let Some(items) = load_permanent() {
        let max_id = items.iter().map(|e| e.id).max().unwrap_or(0);
        if max_id >= NEXT_ID.load(Ordering::Relaxed) {
            NEXT_ID.store(max_id + 1, Ordering::Relaxed);
        }
        lock(state()).permanent = items;
    }
    let secret_refs = secrets::load_metadata();
    if !secret_refs.is_empty() {
        let max_id = secret_refs.iter().map(|s| s.id).max().unwrap_or(0);
        if max_id >= NEXT_ID.load(Ordering::Relaxed) {
            NEXT_ID.store(max_id + 1, Ordering::Relaxed);
        }
        lock(state()).secrets = secret_refs;
    }
    if config::get().persist_history
        && let Some(items) = load_history()
    {
        let max_id = items.iter().map(|e| e.id).max().unwrap_or(0);
        if max_id >= NEXT_ID.load(Ordering::Relaxed) {
            NEXT_ID.store(max_id + 1, Ordering::Relaxed);
        }
        let cfg = config::get();
        let cap = cfg.history_size.max(1);
        let mut s = lock(state());
        // Drop anything over the size cap too, so lowering the cap (or
        // upgrading from a version without one) frees memory on restart.
        for entry in items
            .into_iter()
            .filter(|e| e.text.len() <= cfg.max_entry_bytes)
            .take(cap)
        {
            s.history.push_back(entry);
        }
        drop(s);
        // Re-save immediately so any legacy plaintext file gets rewritten
        // encrypted at startup, without waiting for the next mutation.
        save_history();
    }
    // Same for permanent — re-save to ensure encryption.
    save_permanent();
    bump_generation();

    std::thread::Builder::new()
        .name("clipboard-watch".into())
        .spawn(supervise_watcher)
        .expect("spawn clipboard watcher");
    std::thread::Builder::new()
        .name("heartbeat".into())
        .spawn(heartbeat)
        .expect("spawn heartbeat");
}

/// The capture thread. `start_watch` is meant to run forever; if it ever
/// returns (or the watcher cannot be built), log it and build a new one a
/// second later instead of letting capture end silently.
fn supervise_watcher() {
    if let Ok(ctx) = ClipboardContext::new()
        && !is_sensitive_payload(&ctx)
        && let Ok(text) = ctx.get_text()
    {
        push_text(text);
    }
    loop {
        match ClipboardWatcherContext::<Handler>::new() {
            Ok(mut watcher) => {
                watcher.add_handler(Handler);
                eprintln!("hoarder: clipboard watcher started");
                watcher.start_watch();
                eprintln!("hoarder: clipboard watcher stopped; restarting");
            }
            Err(e) => {
                eprintln!("hoarder: clipboard watcher init failed: {e:?}; retrying");
            }
        }
        std::thread::sleep(WATCHER_RESTART_DELAY);
    }
}

fn heartbeat() {
    loop {
        std::thread::sleep(HEARTBEAT);
        let items = {
            let s = lock(state());
            s.history.len() + s.permanent.len()
        };
        let captures = CAPTURES.load(Ordering::Relaxed);
        eprintln!("hoarder: heartbeat items={items} captures={captures}");
    }
}

struct Handler;

impl ClipboardHandler for Handler {
    fn on_clipboard_change(&mut self) {
        if let Ok(ctx) = ClipboardContext::new() {
            if is_sensitive_payload(&ctx) {
                eprintln!("hoarder: skipped sensitive clipboard payload");
                return;
            }
            if let Ok(text) = ctx.get_text() {
                if take_suppressed_if(&text) {
                    eprintln!("hoarder: skipped our own clipboard write");
                    return;
                }
                push_text(text);
            }
        }
    }
}

/// Returns true if the current clipboard advertises a UTI signalling that the
/// payload is sensitive (password managers / keychain tooling set these). Best
/// described at <https://nspasteboard.org>.
fn is_sensitive_payload(ctx: &ClipboardContext) -> bool {
    if !config::get().skip_sensitive_clipboard {
        return false;
    }
    let Ok(formats) = ctx.available_formats() else {
        return false;
    };
    formats.iter().any(|f| {
        matches!(
            f.as_str(),
            "org.nspasteboard.ConcealedType"
                | "org.nspasteboard.TransientType"
                | "org.nspasteboard.AutoGeneratedType"
                | "com.agilebits.onepassword.concealed"
                | "com.apple.is-sensitive"
        )
    })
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

fn push_text(text: String) {
    CAPTURES.fetch_add(1, Ordering::Relaxed);
    let text = tidy(text);
    if text.is_empty() {
        return;
    }
    let cfg = config::get();
    if cfg.capture_paused {
        return;
    }
    if text.len() > cfg.max_entry_bytes {
        eprintln!(
            "hoarder: skipped {} byte clipboard payload (max_entry_bytes = {})",
            text.len(),
            cfg.max_entry_bytes
        );
        return;
    }
    let cap = cfg.history_size.max(1);
    let mut s = lock(state());
    let State {
        history, permanent, ..
    } = &mut *s;
    let changed = insert_text(history, permanent, &text, cap, || {
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    });
    drop(s);
    if changed {
        bump_generation();
        save_history();
    }
}

/// Insert `text` at the front of `history`, enforcing `cap`. Pure so it can
/// be unit-tested without the global state.
///
/// - Identical to the newest entry → no-op.
/// - Identical to a pinned entry → no-op (it's already one keystroke away,
///   and duplicating it would only cost memory).
/// - Already somewhere in history → moved to the front with a fresh
///   timestamp, keeping its id. This is what stops "copy A, copy B, copy A"
///   from accumulating duplicates until the cap evicts them.
/// - Otherwise → new entry with an id from `new_id`.
///
/// Returns true if `history` changed.
fn insert_text(
    history: &mut VecDeque<Entry>,
    permanent: &[Entry],
    text: &str,
    cap: usize,
    new_id: impl FnOnce() -> u64,
) -> bool {
    if history.front().is_some_and(|e| &*e.text == text) {
        return false;
    }
    if permanent.iter().any(|e| &*e.text == text) {
        return false;
    }
    let entry = match history.iter().position(|e| &*e.text == text) {
        Some(idx) => {
            let mut e = history.remove(idx).expect("position in range");
            e.captured_at = SystemTime::now();
            e
        }
        None => Entry {
            id: new_id(),
            text: Arc::from(text),
            captured_at: SystemTime::now(),
            label: None,
            slot: None,
        },
    };
    history.push_front(entry);
    while history.len() > cap.max(1) {
        history.pop_back();
    }
    true
}

/// Move an entry from history → permanent (pin) or permanent → history-front (unpin).
/// Returns the new pinned state, or None if the id wasn't found anywhere.
pub fn toggle_pin(id: u64) -> Option<bool> {
    let mut s = lock(state());

    if let Some(idx) = s.permanent.iter().position(|e| e.id == id) {
        let entry = s.permanent.remove(idx);
        s.history.push_front(entry);
        let cap = config::get().history_size.max(1);
        while s.history.len() > cap {
            s.history.pop_back();
        }
        drop(s);
        bump_generation();
        save_permanent();
        save_history();
        eprintln!("hoarder: unpinned #{id}");
        return Some(false);
    }

    if let Some(idx) = s.history.iter().position(|e| e.id == id) {
        let entry = s.history.remove(idx).unwrap();
        s.permanent.push(entry);
        drop(s);
        bump_generation();
        save_permanent();
        save_history();
        eprintln!("hoarder: pinned #{id}");
        return Some(true);
    }

    None
}

/// Convert an existing history/permanent entry into a secret. Stores the value
/// in the OS keychain and removes the original entry from memory + persisted
/// permanent.json. Returns true on success.
pub fn save_as_secret(id: u64, label: String) -> bool {
    let mut s = lock(state());

    let value = if let Some(idx) = s.history.iter().position(|e| e.id == id) {
        let entry = s.history.remove(idx).unwrap();
        entry.text
    } else if let Some(idx) = s.permanent.iter().position(|e| e.id == id) {
        let entry = s.permanent.remove(idx);
        entry.text
    } else {
        return false;
    };

    drop(s);

    if let Err(e) = secrets::save(id, &value) {
        eprintln!("hoarder: secret save failed: {e}");
        // Put the entry back so we don't lose data
        let mut s = lock(state());
        s.history.push_front(Entry {
            id,
            text: value,
            captured_at: SystemTime::now(),
            label: None,
            slot: None,
        });
        drop(s);
        bump_generation();
        return false;
    }

    let mut s = lock(state());
    s.secrets.push(SecretRef {
        id,
        label: label.clone(),
        created_at: SystemTime::now(),
        slot: None,
    });
    let refs = s.secrets.clone();
    drop(s);
    bump_generation();
    secrets::save_metadata(&refs);
    save_permanent();
    save_history();
    // The value is still sitting in the system clipboard from the copy
    // that captured it. Clear it so it can't be pasted by accident or
    // picked up by another clipboard tool.
    if let Ok(ctx) = ClipboardContext::new()
        && ctx.get_text().ok().as_deref() == Some(&*value)
    {
        match ctx.clear() {
            Ok(()) => eprintln!("hoarder: cleared secret from the system clipboard"),
            Err(e) => eprintln!("hoarder: could not clear clipboard: {e:?}"),
        }
    }
    eprintln!("hoarder: saved secret #{id} {label:?}");
    true
}

/// Name (or un-name, with `None`) a history/pinned entry.
pub fn set_label(id: u64, label: Option<String>) -> bool {
    let mut s = lock(state());
    let State {
        history, permanent, ..
    } = &mut *s;
    let Some(e) = permanent
        .iter_mut()
        .chain(history.iter_mut())
        .find(|e| e.id == id)
    else {
        return false;
    };
    e.label = label
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string());
    drop(s);
    bump_generation();
    save_permanent();
    save_history();
    eprintln!("hoarder: labelled #{id}");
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
    eprintln!("hoarder: renamed secret #{id}");
    true
}

/// Give `id` (an entry or a secret) slot hotkey `slot` (1–9), taking it
/// away from whoever had it. Assigning the slot an item already has clears
/// it. Returns the item's new slot, or None if `id` was not found.
pub fn assign_slot(id: u64, slot: u8) -> Option<Option<u8>> {
    let mut s = lock(state());
    let State {
        history,
        permanent,
        secrets: secret_refs,
    } = &mut *s;
    let result = assign_slot_in(permanent, history, secret_refs, id, slot)?;
    let refs = secret_refs.clone();
    drop(s);
    bump_generation();
    save_permanent();
    save_history();
    secrets::save_metadata(&refs);
    eprintln!("hoarder: slot {slot} → #{id} ({result:?})");
    Some(result)
}

/// Pure core of `assign_slot`, for tests.
fn assign_slot_in(
    permanent: &mut [Entry],
    history: &mut VecDeque<Entry>,
    secret_refs: &mut [SecretRef],
    id: u64,
    slot: u8,
) -> Option<Option<u8>> {
    let slot = Some(slot);
    let current = permanent
        .iter()
        .chain(history.iter())
        .find(|e| e.id == id)
        .map(|e| e.slot)
        .or_else(|| secret_refs.iter().find(|r| r.id == id).map(|r| r.slot))?;
    let new_slot = if current == slot { None } else { slot };
    for e in permanent.iter_mut().chain(history.iter_mut()) {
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

/// Remove a clip (history or pinned) outright.
pub fn delete_entry(id: u64) -> bool {
    let mut s = lock(state());
    let before = s.history.len() + s.permanent.len();
    s.history.retain(|e| e.id != id);
    s.permanent.retain(|e| e.id != id);
    let removed = s.history.len() + s.permanent.len() < before;
    drop(s);
    if removed {
        bump_generation();
        save_history();
        save_permanent();
        eprintln!("hoarder: deleted #{id}");
    }
    removed
}

pub fn delete_secret(id: u64) {
    let mut s = lock(state());
    s.secrets.retain(|r| r.id != id);
    let refs = s.secrets.clone();
    drop(s);
    bump_generation();
    secrets::save_metadata(&refs);
    let _ = secrets::delete(id);
    eprintln!("hoarder: deleted secret #{id}");
}

fn history_path() -> Option<PathBuf> {
    crate::paths::file("history.json")
}

fn load_history() -> Option<Vec<Entry>> {
    let p = history_path()?;
    let bytes = std::fs::read(&p).ok()?;
    if let Some(plain) = crypto::decrypt(&bytes) {
        return serde_json::from_slice::<Vec<Entry>>(&plain).ok();
    }
    // Legacy plaintext fallback — re-save below in start_capture once state is
    // populated so we eagerly migrate without waiting for a mutation.
    if let Ok(items) = serde_json::from_slice::<Vec<Entry>>(&bytes) {
        eprintln!("hoarder: migrating history.json from plaintext to encrypted");
        return Some(items);
    }
    None
}

fn save_history() {
    if !config::get().persist_history {
        return;
    }
    let Some(p) = history_path() else {
        return;
    };
    let history: Vec<Entry> = lock(state()).history.iter().cloned().collect();
    let Ok(json) = serde_json::to_vec(&history) else {
        eprintln!("hoarder: failed to serialize history");
        return;
    };
    let Some(blob) = crypto::encrypt(&json) else {
        eprintln!("hoarder: encrypt failed; refusing to write plaintext history");
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = crate::paths::atomic_write(&p, &blob) {
        eprintln!("hoarder: failed to write history: {e}");
    }
}

/// Wipe the persisted history file. State.history is untouched.
pub fn clear_persisted_history() {
    if let Some(p) = history_path() {
        let _ = std::fs::remove_file(p);
    }
}

fn permanent_path() -> Option<PathBuf> {
    crate::paths::file("permanent.json")
}

fn load_permanent() -> Option<Vec<Entry>> {
    let p = permanent_path()?;
    let bytes = std::fs::read(&p).ok()?;
    if let Some(plain) = crypto::decrypt(&bytes) {
        return serde_json::from_slice(&plain).ok();
    }
    if let Ok(items) = serde_json::from_slice::<Vec<Entry>>(&bytes) {
        eprintln!("hoarder: migrating permanent.json from plaintext to encrypted");
        return Some(items);
    }
    None
}

fn save_permanent() {
    let Some(p) = permanent_path() else {
        return;
    };
    let permanent = lock(state()).permanent.clone();
    let Ok(json) = serde_json::to_vec(&permanent) else {
        eprintln!("hoarder: failed to serialize permanent");
        return;
    };
    let Some(blob) = crypto::encrypt(&json) else {
        eprintln!("hoarder: encrypt failed; refusing to write plaintext permanent");
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = crate::paths::atomic_write(&p, &blob) {
        eprintln!("hoarder: failed to write permanent: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, text: &str) -> Entry {
        Entry {
            id,
            text: Arc::from(text),
            captured_at: SystemTime::UNIX_EPOCH,
            label: None,
            slot: None,
        }
    }

    fn secret(id: u64, label: &str) -> SecretRef {
        SecretRef {
            id,
            label: label.into(),
            created_at: SystemTime::UNIX_EPOCH,
            slot: None,
        }
    }

    fn texts(h: &VecDeque<Entry>) -> Vec<&str> {
        h.iter().map(|e| &*e.text).collect()
    }

    #[test]
    fn inserts_newest_first_and_evicts_past_cap() {
        let mut h = VecDeque::new();
        let mut next = 1u64;
        let mut id = || {
            next += 1;
            next
        };
        for t in ["a", "b", "c", "d"] {
            assert!(insert_text(&mut h, &[], t, 3, &mut id));
        }
        assert_eq!(texts(&h), ["d", "c", "b"]);
    }

    #[test]
    fn repeat_of_newest_is_a_noop() {
        let mut h = VecDeque::from([entry(1, "a")]);
        assert!(!insert_text(&mut h, &[], "a", 10, || 2));
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn repeat_deeper_in_history_moves_to_front_keeping_id() {
        let mut h = VecDeque::from([entry(3, "c"), entry(2, "b"), entry(1, "a")]);
        assert!(insert_text(&mut h, &[], "a", 10, || 99));
        assert_eq!(texts(&h), ["a", "c", "b"]);
        assert_eq!(
            h.front().unwrap().id,
            1,
            "dedupe must not allocate a new id"
        );
        assert_eq!(h.len(), 3, "dedupe must not grow history");
    }

    #[test]
    fn text_matching_a_pinned_entry_is_not_duplicated() {
        let pinned = [entry(7, "pinned")];
        let mut h = VecDeque::new();
        assert!(!insert_text(&mut h, &pinned, "pinned", 10, || 8));
        assert!(h.is_empty());
    }

    #[test]
    fn cap_of_zero_is_treated_as_one() {
        let mut h = VecDeque::new();
        assert!(insert_text(&mut h, &[], "a", 0, || 1));
        assert!(insert_text(&mut h, &[], "b", 0, || 2));
        assert_eq!(texts(&h), ["b"]);
    }

    #[test]
    fn snapshot_nth_walks_pinned_then_history_then_secrets() {
        let snap = Snapshot {
            permanent: vec![entry(1, "p")],
            history: vec![entry(2, "h")],
            secrets: vec![secret(3, "s")],
        };
        assert!(matches!(snap.nth(0), Some(SlotItem::Entry(e)) if e.id == 1));
        assert!(matches!(snap.nth(1), Some(SlotItem::Entry(e)) if e.id == 2));
        assert!(matches!(snap.nth(2), Some(SlotItem::Secret(s)) if s.id == 3));
        assert!(snap.nth(3).is_none());
    }

    #[test]
    fn explicit_slot_beats_position() {
        let mut snap = Snapshot {
            permanent: vec![entry(1, "p")],
            history: vec![entry(2, "h")],
            secrets: vec![secret(3, "s")],
        };
        snap.secrets[0].slot = Some(1);
        snap.history[0].slot = Some(3);
        assert!(matches!(snap.nth(0), Some(SlotItem::Secret(s)) if s.id == 3));
        assert!(
            matches!(snap.nth(1), Some(SlotItem::Entry(e)) if e.id == 2),
            "slot 2 falls back to position"
        );
        assert!(matches!(snap.nth(2), Some(SlotItem::Entry(e)) if e.id == 2));
    }

    #[test]
    fn poisoned_store_lock_keeps_last_good_state() {
        {
            let mut s = lock(state());
            s.history.clear();
            s.history.push_front(entry(41, "last good"));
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
        assert_eq!(
            texts(&snap.history.iter().cloned().collect()),
            ["last good"]
        );
        assert!(!state().is_poisoned(), "recovery clears the poison");
        // And the store keeps working afterwards.
        lock(state()).history.push_front(entry(42, "after"));
        assert_eq!(snapshot().history.len(), 2);
    }

    #[test]
    fn assign_slot_moves_and_toggles() {
        let mut permanent = vec![entry(1, "p")];
        let mut history = VecDeque::from([entry(2, "h")]);
        let mut secrets = vec![secret(3, "s")];
        assert_eq!(
            assign_slot_in(&mut permanent, &mut history, &mut secrets, 1, 4),
            Some(Some(4))
        );
        assert_eq!(permanent[0].slot, Some(4));
        // Same slot to a secret steals it.
        assert_eq!(
            assign_slot_in(&mut permanent, &mut history, &mut secrets, 3, 4),
            Some(Some(4))
        );
        assert_eq!(permanent[0].slot, None);
        assert_eq!(secrets[0].slot, Some(4));
        // Assigning the slot it already has clears it.
        assert_eq!(
            assign_slot_in(&mut permanent, &mut history, &mut secrets, 3, 4),
            Some(None)
        );
        assert_eq!(secrets[0].slot, None);
        assert_eq!(
            assign_slot_in(&mut permanent, &mut history, &mut secrets, 99, 1),
            None
        );
    }
}
