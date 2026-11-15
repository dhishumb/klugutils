//! Notes (3.5.0): short texts written on purpose, kept apart from the
//! clipboard history so nothing ever evicts or clears them (decision 1 of
//! `docs/plans/pluck-notes-tatami.md`).
//!
//! In memory behind a `Mutex` with a generation counter, like `store.rs`;
//! on disk in `~/.pluck/notes.json`, encrypted with `crypto::encrypt`
//! (the `HRDR1` format) and written with `paths::atomic_write`. The
//! history cap, "Persist history", `pluck clear` and
//! `store::clear_persisted_history` never touch it. Note contents are
//! never logged: the log says `note saved (id 7, 42 chars)`.
//!
//! `Notes` is the pure model (create / update / delete with the blank and
//! unchanged rules); `read_file` / `write_file` take the cipher as
//! closures so tests run them against a scratch dir and a fixed key.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{crypto, paths};

pub const NOTES_FILE: &str = "notes.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    /// One line; may be blank (lists then show the body's first line).
    pub label: String,
    pub text: String,
    /// Unix seconds.
    pub created: u64,
    /// Unix seconds; moves only when the label or the text changed.
    pub updated: u64,
    /// Shown in a monospace font (3.19.0, the editor's `Ctrl+Shift+m`:
    /// code and JSON snippets). A file from before reads as false; an
    /// older Pluck ignores it (and drops it when it saves).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
}

impl Note {
    /// What a list shows for it: the label, or the body's first non-blank
    /// line when the label is blank.
    pub fn title(&self) -> &str {
        let label = self.label.trim();
        if label.is_empty() {
            first_line(&self.text)
        } else {
            label
        }
    }

    /// Characters in the label and the body, for the log.
    pub fn chars(&self) -> usize {
        self.label.chars().count() + self.text.chars().count()
    }
}

/// The first non-blank line of `text`, trimmed ("" when there is none).
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// Nothing worth keeping: the label and the body are blank after trimming.
pub fn is_blank(label: &str, text: &str) -> bool {
    label.trim().is_empty() && text.trim().is_empty()
}

/// The result of `Notes::update`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Changed,
    /// Same label and text: nothing to save, `updated` stays.
    Unchanged,
    /// No note with that id (deleted meanwhile).
    Missing,
}

/// The notes, oldest first, and the next id. Pure: no clock, no I/O.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notes {
    list: Vec<Note>,
    next_id: u64,
}

impl Notes {
    pub fn from_list(list: Vec<Note>) -> Notes {
        let next_id = list.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        Notes { list, next_id }
    }

    pub fn list(&self) -> &[Note] {
        &self.list
    }

    pub fn get(&self, id: u64) -> Option<&Note> {
        self.list.iter().find(|n| n.id == id)
    }

    /// A new note, unless the label and the body are both blank. The
    /// label is kept on one line, trimmed.
    pub fn create(&mut self, label: &str, text: &str, now: u64) -> Option<u64> {
        if is_blank(label, text) {
            return None;
        }
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.list.push(Note {
            id,
            label: clean_label(label),
            text: text.to_string(),
            created: now,
            updated: now,
            mono: false,
        });
        Some(id)
    }

    /// Replace a note's label and text. An existing note emptied this way
    /// is kept (deleting is explicit); `updated` moves only on a change.
    pub fn update(&mut self, id: u64, label: &str, text: &str, now: u64) -> Update {
        let Some(n) = self.list.iter_mut().find(|n| n.id == id) else {
            return Update::Missing;
        };
        let label = clean_label(label);
        if n.label == label && n.text == text {
            return Update::Unchanged;
        }
        n.label = label;
        n.text = text.to_string();
        n.updated = now.max(n.updated);
        Update::Changed
    }

    /// The monospace flag; true when it changed. `updated` stays: the
    /// note's words did not change.
    pub fn set_mono(&mut self, id: u64, mono: bool) -> bool {
        match self.list.iter_mut().find(|n| n.id == id) {
            Some(n) if n.mono != mono => {
                n.mono = mono;
                true
            }
            _ => false,
        }
    }

    pub fn delete(&mut self, id: u64) -> Option<Note> {
        let i = self.list.iter().position(|n| n.id == id)?;
        Some(self.list.remove(i))
    }
}

/// A label is one line: line breaks become spaces, the ends are trimmed.
fn clean_label(label: &str) -> String {
    label
        .split(['\n', '\r'])
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

// ───────────────────────── files ─────────────────────────

/// Why `read_file` returned no notes.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    /// The file exists but does not decrypt or parse.
    Unreadable,
    Io(String),
}

/// The notes in `path`, decrypted with `decrypt`. A missing file is no
/// notes.
pub fn read_file(
    path: &Path,
    decrypt: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<Vec<Note>, ReadError> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(ReadError::Io(e.to_string())),
    };
    decrypt(&bytes)
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .ok_or(ReadError::Unreadable)
}

/// Write `notes` to `path`, encrypted with `encrypt`, atomically. Refuses
/// to write plaintext when encryption fails.
pub fn write_file(
    path: &Path,
    notes: &[Note],
    encrypt: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<(), String> {
    let json = serde_json::to_vec(notes).map_err(|e| format!("serialize notes: {e}"))?;
    let blob = encrypt(&json).ok_or("encrypt failed; refusing to write plaintext notes")?;
    paths::atomic_write(path, &blob).map_err(|e| format!("write {NOTES_FILE}: {e}"))
}

// ───────────────────────── the daemon's notes ─────────────────────────

static STATE: Mutex<Option<Notes>> = Mutex::new(None);
/// Bumped on every change; the panel polls it (one atomic load).
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Serializes writes: each save writes the state current when it holds
/// this lock, so the last write on disk is always the latest state.
static SAVE: Mutex<()> = Mutex::new(());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn path() -> Option<PathBuf> {
    paths::file(NOTES_FILE)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Load `notes.json` (daemon start). An unreadable file is moved aside to
/// `notes.json.corrupt`, never overwritten, and Pluck starts with none.
pub fn init() {
    let mut list = Vec::new();
    if !crypto::available() {
        say!("notes: closed, no key; {NOTES_FILE} is left as it is");
    } else if let Some(p) = path() {
        match read_file(&p, crypto::decrypt) {
            Ok(l) => list = l,
            Err(e) => {
                let aside = p.with_extension("json.corrupt");
                say!(
                    "{NOTES_FILE} could not be read ({e:?}); moved it to {} and starting with no notes",
                    aside.display()
                );
                let _ = std::fs::rename(&p, &aside);
            }
        }
    }
    say!("notes: {} loaded", list.len());
    *lock(&STATE) = Some(Notes::from_list(list));
    GENERATION.fetch_add(1, Ordering::Release);
}

fn with<R>(f: impl FnOnce(&mut Notes) -> R) -> R {
    let mut s = lock(&STATE);
    f(s.get_or_insert_with(Notes::default))
}

/// Every note (oldest first).
/// How many notes are loaded.
pub fn count() -> usize {
    lock(&STATE).as_ref().map_or(0, |n| n.list().len())
}

pub fn snapshot() -> Vec<Note> {
    with(|n| n.list().to_vec())
}

pub fn get(id: u64) -> Option<Note> {
    with(|n| n.get(id).cloned())
}

/// Create a note (None when blank); saved in the background.
pub fn create(label: &str, text: &str) -> Option<u64> {
    let (id, chars) = with(|n| {
        let id = n.create(label, text, now())?;
        Some((id, n.get(id).map_or(0, Note::chars)))
    })?;
    changed();
    say!("note saved (id {id}, {chars} chars)");
    Some(id)
}

/// Save a note's label and text; true when something changed.
pub fn update(id: u64, label: &str, text: &str) -> bool {
    let (result, chars) = with(|n| {
        let r = n.update(id, label, text, now());
        (r, n.get(id).map_or(0, Note::chars))
    });
    match result {
        Update::Changed => {
            changed();
            say!("note saved (id {id}, {chars} chars)");
            true
        }
        Update::Unchanged => false,
        Update::Missing => {
            say!("note {id} is gone; nothing saved");
            false
        }
    }
}

/// Show a note in monospace or not (the editor's toggle); saved in the
/// background like an edit.
pub fn set_mono(id: u64, mono: bool) {
    if with(|n| n.set_mono(id, mono)) {
        changed();
        say!("note {id}: monospace {}", if mono { "on" } else { "off" });
    }
}

pub fn delete(id: u64) -> Option<Note> {
    let gone = with(|n| n.delete(id))?;
    changed();
    say!("note deleted (id {id})");
    Some(gone)
}

/// Bump the generation and write the file on a worker thread (the UI
/// thread must not wait for the fsyncs while someone types).
fn changed() {
    GENERATION.fetch_add(1, Ordering::Release);
    std::thread::spawn(save_now);
}

/// Write the current notes to `notes.json`.
fn save_now() {
    let _one_at_a_time = lock(&SAVE);
    let Some(p) = path() else {
        return;
    };
    let list = snapshot();
    if let Err(e) = write_file(&p, &list, crypto::encrypt) {
        say!("notes: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [9u8; 32];

    fn enc(b: &[u8]) -> Option<Vec<u8>> {
        crypto::encrypt_with(&KEY, b)
    }

    fn dec(b: &[u8]) -> Option<Vec<u8>> {
        crypto::decrypt_with(&KEY, b)
    }

    #[test]
    fn create_update_delete_round_trip_through_the_encrypted_file() {
        let dir = paths::test_dir("notes-roundtrip");
        let file = dir.join(NOTES_FILE);
        assert_eq!(read_file(&file, dec), Ok(Vec::new()), "no file: no notes");

        let mut n = Notes::default();
        let a = n.create("  standup \n", "ask about the cache bust\nping ops", 100);
        let b = n.create("", "milk, eggs", 200);
        assert_eq!((a, b), (Some(1), Some(2)));
        assert_eq!(n.get(1).unwrap().label, "standup", "one line, trimmed");
        write_file(&file, n.list(), enc).unwrap();

        let raw = std::fs::read(&file).unwrap();
        assert_eq!(&raw[..6], b"HRDR1\0", "notes.json is encrypted");
        assert!(
            !String::from_utf8_lossy(&raw).contains("standup"),
            "no plaintext on disk"
        );

        let mut back = Notes::from_list(read_file(&file, dec).unwrap());
        assert_eq!(back, n);
        assert_eq!(
            back.update(2, "groceries", "milk, eggs", 300),
            Update::Changed
        );
        assert_eq!(back.delete(1).map(|x| x.label), Some("standup".into()));
        assert_eq!(back.create("next", "", 400), Some(3), "ids never reused");
        write_file(&file, back.list(), enc).unwrap();
        let again = read_file(&file, dec).unwrap();
        assert_eq!(
            again
                .iter()
                .map(|x| (x.id, x.label.as_str(), x.updated))
                .collect::<Vec<_>>(),
            [(2, "groceries", 300), (3, "next", 400)]
        );
        // A different key does not read it, and says so.
        let wrong = |b: &[u8]| crypto::decrypt_with(&[1u8; 32], b);
        assert_eq!(read_file(&file, wrong), Err(ReadError::Unreadable));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_blank_new_note_is_not_created_but_an_emptied_one_is_kept() {
        let mut n = Notes::default();
        assert_eq!(n.create("  ", " \n\t", 1), None);
        assert!(n.list().is_empty());
        let id = n.create("x", "", 1).unwrap();
        assert_eq!(n.update(id, " ", "  ", 2), Update::Changed);
        assert_eq!(n.list().len(), 1, "deleting is explicit");
        assert_eq!(n.update(99, "a", "b", 3), Update::Missing);
    }

    /// 3.19.0's monospace flag: kept in the file, absent from a file
    /// written before it (read as off), and not an edit.
    #[test]
    fn the_monospace_flag_round_trips_and_older_files_read_as_off() {
        let mut n = Notes::default();
        let id = n.create("json", "{}", 10).unwrap();
        assert!(n.set_mono(id, true));
        assert!(!n.set_mono(id, true), "unchanged");
        assert!(!n.set_mono(99, true), "missing");
        assert_eq!(n.get(id).unwrap().updated, 10, "not an edit");
        let json = serde_json::to_string(n.list()).unwrap();
        assert!(json.contains("\"mono\":true"), "{json}");
        let back: Vec<Note> = serde_json::from_str(&json).unwrap();
        assert!(back[0].mono);
        let old = r#"[{"id":1,"label":"a","text":"b","created":1,"updated":2}]"#;
        let back: Vec<Note> = serde_json::from_str(old).unwrap();
        assert!(!back[0].mono);
        // Off is not written at all (an older Pluck reads the same file).
        n.set_mono(id, false);
        assert!(!serde_json::to_string(n.list()).unwrap().contains("mono"));
    }

    #[test]
    fn updated_moves_only_on_a_change() {
        let mut n = Notes::default();
        let id = n.create("label", "body", 10).unwrap();
        assert_eq!(n.update(id, "label ", "body", 20), Update::Unchanged);
        assert_eq!(n.get(id).unwrap().updated, 10);
        assert_eq!(n.update(id, "label", "body!", 30), Update::Changed);
        let note = n.get(id).unwrap();
        assert_eq!((note.created, note.updated), (10, 30));
    }

    #[test]
    fn title_falls_back_to_the_first_body_line() {
        let note = |label: &str, text: &str| Note {
            id: 1,
            label: label.into(),
            text: text.into(),
            created: 0,
            updated: 0,
            mono: false,
        };
        assert_eq!(note("standup", "a\nb").title(), "standup");
        assert_eq!(note(" ", "\n  milk, eggs \nbread").title(), "milk, eggs");
        assert_eq!(note("", "").title(), "");
        assert_eq!(note("ab", "cd").chars(), 4);
    }

    /// `pluck clear` and the history cap act on `items.json` through the
    /// store; the notes live in their own file the store never names.
    #[test]
    fn notes_are_not_a_store_file() {
        assert_ne!(NOTES_FILE, crate::store::ITEMS_FILE);
        let store_src = include_str!("store.rs");
        assert!(
            !store_src.contains("notes"),
            "store.rs must not reach into the notes"
        );
    }
}
