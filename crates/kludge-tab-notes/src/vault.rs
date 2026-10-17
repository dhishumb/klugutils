//! The vault folder: every note also a file, synced both ways.
//!
//! `[notes] vault = "~/notes"` keeps each note as
//! `<vault>/<category path>/<slug>.md` with front matter (`id`, `title`,
//! `tags`, `category`, `updated`). One sync pass ([`reconcile`]) compares
//! the notes, the files and what each looked like at the last pass (the
//! `notes/vault` KV rows: path, file hash, note `updated_at`, title,
//! category) and settles every difference:
//!
//! | note | file | does |
//! | --- | --- | --- |
//! | same | same | nothing (a renamed / re-categorised note moves its file) |
//! | changed | same | rewrites the file (moving it when the title / category changed) |
//! | same | changed | updates the note from the file |
//! | changed | changed | a conflict: both kept - the file's text becomes a new note `<title> (disk)`, flagged, and the note's version is written |
//! | same | gone | trashes the note (the file was deleted) |
//! | changed | gone | writes the file again (the note was edited since) |
//! | gone | there | moves the file to `<vault>/.trash/` (deleted / trashed in kludge) |
//! | - | new | a new note from the file (category from its folder) |
//!
//! A file moved to another folder keeps its note (found by the `id` in
//! its front matter) and the note takes the folder as its category. With
//! no sync record (a fresh vault, a lost table) the newer side wins: the
//! file's mtime against the note's `updated_at`.
//!
//! Passes run on one worker thread per vault ([`VaultSync`], shared by
//! every session's tab, started only when a vault is set): a tab's save
//! asks for one, and so does the file watcher (`notify`, as the HTTP tab's
//! linked folders) on any change, debounced. Sessions see the result
//! through [`VaultSync::generation`] in `poll`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::import::{file_times, is_note_file, parse_file, walk_files};
use crate::store::{LIST_LIMIT, NoteStore, text_hash};
use crate::{NotePayload, new_note_id, slugify_title};

const TABLE: &str = kludge_storage::NOTES_VAULT_TABLE;

/// Where a note's file was, and what both sides looked like, at the last
/// sync.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SyncRecord {
    /// Relative to the vault, `/`-separated.
    pub path: String,
    /// The file text's hash.
    pub hash: String,
    /// The note's `updated_at`.
    pub updated_at: i64,
    pub title: String,
    #[serde(default)]
    pub category: Option<String>,
}

/// What one pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pass {
    /// Files written for notes (new or changed).
    pub written: usize,
    /// Files moved (a rename / category change).
    pub moved: usize,
    /// Notes updated from their files.
    pub from_disk: usize,
    /// Notes made from new files.
    pub created: usize,
    /// Conflicts (a `(disk)` copy each).
    pub conflicts: usize,
    /// Notes trashed because their file was deleted.
    pub trashed_notes: usize,
    /// Files moved to `.trash/` because their note was.
    pub trashed_files: usize,
}

impl Pass {
    /// Notes changed in the store (sessions reload).
    pub fn notes_changed(&self) -> bool {
        self.from_disk + self.created + self.conflicts + self.trashed_notes > 0
    }

    /// One status line, or `None` when nothing happened.
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        let mut add = |n: usize, what: &str| {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        };
        add(self.written, "written");
        add(self.moved, "moved");
        add(self.from_disk, "updated from disk");
        add(self.created, "new from disk");
        add(self.conflicts, "conflict(s) - kept both, see (disk)");
        add(self.trashed_notes, "trashed (file deleted)");
        add(self.trashed_files, "file(s) to .trash");
        (!parts.is_empty()).then(|| format!("vault: {}", parts.join(", ")))
    }
}

/// One category path segment made safe for a folder name.
fn safe_segment(s: &str) -> Option<String> {
    let cleaned: String = s
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '-',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// The folder (relative) a category maps to: its segments, made safe.
pub(crate) fn category_dir(category: Option<&str>) -> String {
    category
        .unwrap_or("")
        .split('/')
        .filter_map(safe_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// A note's file path (relative): `<category>/<slug>.md`.
pub(crate) fn note_rel_path(p: &NotePayload, id: &str, disambiguate: bool) -> String {
    let slug = slugify_title(&p.title);
    let slug = if slug.is_empty() {
        "note".to_string()
    } else {
        slug
    };
    let short: String = id.chars().take(6).collect();
    let name = if disambiguate {
        format!("{slug}-{short}.md")
    } else {
        format!("{slug}.md")
    };
    let dir = category_dir(p.category.as_deref());
    if dir.is_empty() {
        name
    } else {
        format!("{dir}/{name}")
    }
}

/// An ISO-8601 UTC timestamp (`2026-10-09T12:00:00Z`).
pub(crate) fn iso_utc(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// The file text of a note: front matter, a blank line, the body.
pub(crate) fn render_file(id: &str, p: &NotePayload) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("id: {id}\n"));
    out.push_str(&format!("title: {}\n", p.title));
    out.push_str(&format!("tags: [{}]\n", p.tags.join(", ")));
    if let Some(c) = p.category.as_deref().filter(|c| !c.is_empty()) {
        out.push_str(&format!("category: {c}\n"));
    }
    // A repo hub note: rewritten above `## Notes` by every index run.
    if crate::hubs::is_hub(&p.tags) {
        out.push_str("generated: true\n");
    }
    out.push_str(&format!("updated: {}\n", iso_utc(p.updated_at)));
    out.push_str("---\n\n");
    out.push_str(&p.body_md);
    if !p.body_md.is_empty() && !p.body_md.ends_with('\n') {
        out.push('\n');
    }
    out
}

struct DiskFile {
    text: String,
    hash: String,
    mtime: i64,
    created: i64,
}

fn state_key(root: &Path, id: &str) -> Vec<u8> {
    format!("{}\n{id}", root.display()).into_bytes()
}

fn load_states(store: &NoteStore, root: &Path) -> HashMap<String, SyncRecord> {
    let prefix = format!("{}\n", root.display());
    store
        .kv
        .iter(TABLE, 0, LIST_LIMIT)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let k = String::from_utf8(k).ok()?;
            let id = k.strip_prefix(&prefix)?.to_string();
            Some((id, serde_json::from_slice(&v).ok()?))
        })
        .collect()
}

fn write_file(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    // Write beside, then rename: a watcher (or an editor) never reads half.
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.kludge-tmp"));
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))
}

/// Remove `dir` and its empty parents, up to (not including) `root`.
fn prune_empty(root: &Path, mut dir: PathBuf) {
    while dir.starts_with(root) && dir != root {
        if std::fs::remove_dir(&dir).is_err() {
            return;
        }
        if !dir.pop() {
            return;
        }
    }
}

fn move_file(root: &Path, from: &str, to: &str) -> Result<(), String> {
    let (a, b) = (root.join(from), root.join(to));
    if let Some(dir) = b.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    std::fs::rename(&a, &b).map_err(|e| format!("move {from} -> {to}: {e}"))?;
    if let Some(dir) = a.parent() {
        prune_empty(root, dir.to_path_buf());
    }
    Ok(())
}

fn trash_file(root: &Path, rel: &str, now: i64) -> Result<(), String> {
    let mut dest = format!(".trash/{rel}");
    if root.join(&dest).exists() {
        dest = match dest.rsplit_once('.') {
            Some((stem, ext)) if !stem.ends_with('/') => format!("{stem}.{now}.{ext}"),
            _ => format!("{dest}.{now}"),
        };
    }
    move_file(root, rel, &dest)
}

/// A new path for `p` that no other file uses.
fn fresh_path(p: &NotePayload, id: &str, taken: &HashSet<String>) -> String {
    let plain = note_rel_path(p, id, false);
    if !taken.contains(&plain.to_lowercase()) {
        return plain;
    }
    note_rel_path(p, id, true)
}

fn folder_category(rel: &str) -> Option<String> {
    Path::new(rel)
        .parent()
        .map(|d| d.to_string_lossy().replace('\\', "/"))
        .filter(|d| !d.is_empty())
}

/// One sync pass over the vault at `root` (see the module docs).
pub(crate) fn reconcile(root: &Path, store: &NoteStore, now: i64) -> Result<Pass, String> {
    if !root.is_dir() {
        return Err(format!(
            "vault folder {} is missing - nothing synced",
            root.display()
        ));
    }
    let mut pass = Pass::default();
    let states = load_states(store, root);
    let mut files: HashMap<String, DiskFile> = HashMap::new();
    for path in walk_files(root, None) {
        if !is_note_file(&path) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let (Ok(meta), Ok(text)) = (std::fs::metadata(&path), std::fs::read_to_string(&path))
        else {
            continue;
        };
        let (created, mtime) = file_times(&meta);
        files.insert(
            rel,
            DiskFile {
                hash: text_hash(&text),
                text,
                mtime,
                created,
            },
        );
    }
    // Which file declares which note id (a moved file keeps its note).
    let mut fm_ids: HashMap<String, String> = HashMap::new();
    let mut rels: Vec<&String> = files.keys().collect();
    rels.sort();
    for rel in rels {
        if let Some(id) = parse_file(&files[rel].text, Path::new(rel)).id {
            fm_ids.entry(id).or_insert_with(|| rel.clone());
        }
    }
    let mut notes = store.list();
    notes.sort_by(|a, b| (a.1.created_at, &a.0).cmp(&(b.1.created_at, &b.0)));
    let note_ids: HashSet<String> = notes.iter().map(|(id, _)| id.clone()).collect();
    let mut taken: HashSet<String> = files.keys().map(|k| k.to_lowercase()).collect();
    for s in states.values() {
        taken.insert(s.path.to_lowercase());
    }
    let mut claimed: HashSet<String> = HashSet::new();
    let mut new_states: Vec<(String, SyncRecord)> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    let mut writes: Vec<(String, NotePayload)> = Vec::new();
    let mut trash: Vec<(String, NotePayload)> = Vec::new();

    // The path a note should live at: where it is, unless its title or
    // category changed since (then a fresh one).
    let place = |id: &str, p: &NotePayload, cur: Option<&str>, taken: &HashSet<String>| -> String {
        if let Some(cur) = cur {
            let plain = note_rel_path(p, id, false);
            let alt = note_rel_path(p, id, true);
            if cur.eq_ignore_ascii_case(&plain) || cur.eq_ignore_ascii_case(&alt) {
                return cur.to_string();
            }
            let mut t = taken.clone();
            t.remove(&cur.to_lowercase());
            return fresh_path(p, id, &t);
        }
        fresh_path(p, id, taken)
    };
    let record = |rel: &str, text_hash: String, p: &NotePayload| SyncRecord {
        path: rel.to_string(),
        hash: text_hash,
        updated_at: p.updated_at,
        title: p.title.clone(),
        category: p.category.clone(),
    };

    for (id, note) in &notes {
        let st = states.get(id);
        // The file bound to this note: its recorded path, or (moved /
        // never recorded) the file whose front matter names it.
        let bound = st
            .map(|s| s.path.clone())
            .filter(|p| files.contains_key(p))
            .or_else(|| fm_ids.get(id).cloned());
        if let Some(b) = &bound {
            claimed.insert(b.clone());
        }
        match (st, bound) {
            (Some(s), None) => {
                if note.updated_at != s.updated_at {
                    let rel = place(id, note, None, &taken);
                    let text = render_file(id, note);
                    write_file(root, &rel, &text)?;
                    taken.insert(rel.to_lowercase());
                    claimed.insert(rel.clone());
                    new_states.push((id.clone(), record(&rel, text_hash(&text), note)));
                    pass.written += 1;
                } else {
                    trash.push((id.clone(), note.clone()));
                    dropped.push(id.clone());
                }
            }
            (st, Some(rel)) => {
                let f = &files[&rel];
                let moved_on_disk = st.is_some_and(|s| s.path != rel);
                let (note_changed, file_changed) = match st {
                    Some(s) => (note.updated_at != s.updated_at, f.hash != s.hash),
                    // No record: the newer side wins.
                    None => {
                        let file_newer = f.mtime > note.updated_at;
                        let same = f.text == render_file(id, note);
                        (!same && !file_newer, !same && file_newer)
                    }
                };
                let mut cur = note.clone();
                if file_changed || moved_on_disk {
                    let parsed = parse_file(&f.text, Path::new(&rel));
                    let mut from_file = note.clone();
                    from_file.title = parsed.title;
                    from_file.body_md = parsed.body;
                    from_file.tags = parsed.tags;
                    from_file.category = match parsed.category {
                        Some(c) => c,
                        None => note.category.clone(),
                    };
                    if moved_on_disk {
                        from_file.category = folder_category(&rel);
                    }
                    if note_changed && file_changed {
                        // Both sides moved on: keep both.
                        let mut disk = from_file.clone();
                        disk.title = format!("{} (disk)", from_file.title);
                        disk.conflict = true;
                        if !disk.tags.iter().any(|t| t == "conflict") {
                            disk.tags.push("conflict".into());
                        }
                        disk.created_at = now;
                        disk.updated_at = now;
                        disk.source_path = None;
                        let disk_id = new_note_id(&format!("{id}:{}", disk.title), now);
                        let disk_rel = fresh_path(&disk, &disk_id, &taken);
                        let text = render_file(&disk_id, &disk);
                        write_file(root, &disk_rel, &text)?;
                        taken.insert(disk_rel.to_lowercase());
                        claimed.insert(disk_rel.clone());
                        new_states
                            .push((disk_id.clone(), record(&disk_rel, text_hash(&text), &disk)));
                        writes.push((disk_id, disk));
                        pass.conflicts += 1;
                    } else {
                        from_file.updated_at = f.mtime.max(st.map_or(0, |s| s.updated_at) + 1);
                        writes.push((id.clone(), from_file.clone()));
                        cur = from_file;
                        pass.from_disk += 1;
                    }
                }
                let want = place(id, &cur, Some(&rel), &taken);
                let mut at = rel.clone();
                if want != rel {
                    move_file(root, &rel, &want)?;
                    taken.insert(want.to_lowercase());
                    claimed.insert(want.clone());
                    at = want;
                    pass.moved += 1;
                }
                let hash = if note_changed {
                    let text = render_file(id, &cur);
                    write_file(root, &at, &text)?;
                    pass.written += 1;
                    text_hash(&text)
                } else {
                    f.hash.clone()
                };
                new_states.push((id.clone(), record(&at, hash, &cur)));
            }
            (None, None) => {
                let rel = place(id, note, None, &taken);
                let text = render_file(id, note);
                write_file(root, &rel, &text)?;
                taken.insert(rel.to_lowercase());
                claimed.insert(rel.clone());
                new_states.push((id.clone(), record(&rel, text_hash(&text), note)));
                pass.written += 1;
            }
        }
    }

    // Notes gone from kludge (trashed / deleted): their files to .trash.
    for (id, s) in &states {
        if note_ids.contains(id) {
            continue;
        }
        if files.contains_key(&s.path) && claimed.insert(s.path.clone()) {
            trash_file(root, &s.path, now)?;
            pass.trashed_files += 1;
        }
        dropped.push(id.clone());
    }

    // Files nobody claims: new notes.
    let mut fresh: Vec<&String> = files.keys().filter(|k| !claimed.contains(*k)).collect();
    fresh.sort();
    for rel in fresh {
        let f = &files[rel];
        let parsed = parse_file(&f.text, Path::new(rel));
        let category = match parsed.category {
            Some(c) => c,
            None => folder_category(rel),
        };
        let id = parsed
            .id
            .filter(|i| !note_ids.contains(i) && !i.trim().is_empty())
            .unwrap_or_else(|| new_note_id(&format!("vault:{rel}"), f.mtime));
        let p = NotePayload {
            title: parsed.title,
            body_md: parsed.body,
            tags: parsed.tags,
            pinned: parsed.pinned,
            attachments: Vec::new(),
            category,
            created_at: f.created,
            updated_at: f.mtime,
            source_path: None,
            conflict: false,
        };
        new_states.push((id.clone(), record(rel, f.hash.clone(), &p)));
        writes.push((id, p));
        pass.created += 1;
    }

    store.upsert_many(&writes)?;
    for (id, p) in &trash {
        store.trash(id, p, now)?;
        pass.trashed_notes += 1;
    }
    for (id, rec) in new_states {
        let bytes = serde_json::to_vec(&rec).map_err(|e| format!("serialize: {e}"))?;
        store
            .kv
            .put(TABLE, &state_key(root, &id), &bytes)
            .map_err(|e| format!("vault state: {e}"))?;
    }
    for id in dropped {
        let _ = store.kv.delete(TABLE, &state_key(root, &id));
    }
    Ok(pass)
}

enum Cmd {
    Sync,
    Fs,
    Stop,
}

/// The vault's sync worker: one thread (and one file watcher) per vault
/// folder, shared by every tab that has it set.
pub struct VaultSync {
    root: PathBuf,
    tx: Mutex<mpsc::Sender<Cmd>>,
    /// Bumped after a pass that changed notes.
    generation: Arc<AtomicU64>,
    /// Passes finished (tests wait on it).
    passes: Arc<AtomicU64>,
    /// The latest pass's summary and its sequence number.
    status: Arc<Mutex<(u64, Option<String>)>>,
}

/// The debounce: a pass runs once changes have been quiet this long.
const QUIET: Duration = Duration::from_millis(200);

impl VaultSync {
    /// Start a worker (and a watcher) over `root`; the first pass runs at
    /// once.
    pub(crate) fn start(root: PathBuf, store: NoteStore) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let me = Arc::new(Self {
            root: root.clone(),
            tx: Mutex::new(tx.clone()),
            generation: Arc::new(AtomicU64::new(0)),
            passes: Arc::new(AtomicU64::new(0)),
            status: Arc::new(Mutex::new((0, None))),
        });
        let (generation, passes, status) =
            (me.generation.clone(), me.passes.clone(), me.status.clone());
        let watch_tx = tx.clone();
        let _ = std::thread::Builder::new()
            .name("kludge-notes-vault".into())
            .spawn(move || {
                let _ = std::fs::create_dir_all(&root);
                let _watcher = watch(&root, watch_tx);
                worker(&root, &store, &rx, &generation, &passes, &status);
            });
        let _ = tx.send(Cmd::Sync);
        me
    }

    /// The running worker for `root`, started on first use and shared by
    /// every tab (sessions) that sets it; stops when the last one drops it.
    pub(crate) fn shared(root: PathBuf, store: NoteStore) -> Arc<Self> {
        static SHARED: Mutex<Vec<(PathBuf, Weak<VaultSync>)>> = Mutex::new(Vec::new());
        let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|(_, w)| w.strong_count() > 0);
        if let Some(v) = g
            .iter()
            .find(|(p, _)| *p == root)
            .and_then(|(_, w)| w.upgrade())
        {
            return v;
        }
        let v = Self::start(root.clone(), store);
        g.push((root, Arc::downgrade(&v)));
        v
    }

    /// The vault folder.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Ask for a pass (after a write in kludge).
    pub(crate) fn sync(&self) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Cmd::Sync);
    }

    /// Bumped after every pass that changed notes.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Passes finished so far.
    #[cfg(test)]
    pub(crate) fn passes(&self) -> u64 {
        self.passes.load(Ordering::Acquire)
    }

    /// The latest pass's summary, with its sequence number.
    pub(crate) fn status(&self) -> (u64, Option<String>) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for VaultSync {
    fn drop(&mut self) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Cmd::Stop);
    }
}

fn watch(root: &Path, tx: mpsc::Sender<Cmd>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let trash = root.join(".trash");
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && !matches!(ev.kind, notify::EventKind::Access(_))
            && ev
                .paths
                .iter()
                .any(|p| !p.starts_with(&trash) && is_note_file(p))
        {
            let _ = tx.send(Cmd::Fs);
        }
    })
    .ok()?;
    w.watch(root, notify::RecursiveMode::Recursive).ok()?;
    Some(w)
}

fn worker(
    root: &Path,
    store: &NoteStore,
    rx: &mpsc::Receiver<Cmd>,
    generation: &AtomicU64,
    passes: &AtomicU64,
    status: &Mutex<(u64, Option<String>)>,
) {
    loop {
        match rx.recv() {
            Ok(Cmd::Stop) | Err(_) => return,
            Ok(Cmd::Sync | Cmd::Fs) => {}
        }
        loop {
            match rx.recv_timeout(QUIET) {
                Ok(Cmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        let line = match reconcile(root, store, crate::now_secs()) {
            Ok(p) => {
                if p.notes_changed() {
                    generation.fetch_add(1, Ordering::AcqRel);
                }
                p.summary()
            }
            Err(e) => Some(format!("vault: {e}")),
        };
        if let Some(line) = line {
            let mut g = status.lock().unwrap_or_else(|e| e.into_inner());
            g.0 += 1;
            g.1 = Some(line);
        }
        passes.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemKv, MemVec, store_over};

    fn note(title: &str, body: &str, cat: Option<&str>, updated: i64) -> NotePayload {
        NotePayload {
            title: title.into(),
            body_md: body.into(),
            tags: vec!["t".into()],
            pinned: false,
            attachments: Vec::new(),
            category: cat.map(str::to_string),
            created_at: 1,
            updated_at: updated,
            source_path: None,
            conflict: false,
        }
    }

    fn vault(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-vault-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn get(store: &NoteStore, id: &str) -> Option<NotePayload> {
        store
            .list()
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, p)| p)
    }

    /// Set a file's mtime (the sync's "newer" uses it).
    fn touch(path: &Path, secs: i64) {
        let t = std::time::UNIX_EPOCH + Duration::from_secs(secs as u64);
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(t).unwrap();
    }

    /// Plan test 2: save -> a file with front matter; an external edit
    /// updates the note; a conflict keeps a flagged `(disk)` copy; a rename
    /// moves the file; a delete each way.
    #[test]
    fn the_vault_syncs_both_ways() {
        let root = vault("rules");
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        store
            .upsert("n1", &note("Groceries", "milk\n", Some("home/lists"), 100))
            .unwrap();
        store
            .upsert("n2", &note("Plan", "q4\n", None, 100))
            .unwrap();

        // A save in kludge -> the file, with front matter.
        let p = reconcile(&root, &store, 1000).unwrap();
        assert_eq!(p.written, 2, "{p:?}");
        let file = root.join("home/lists/groceries.md");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            format!(
                "---\nid: n1\ntitle: Groceries\ntags: [t]\ncategory: home/lists\nupdated: {}\n---\n\nmilk\n",
                iso_utc(100)
            )
        );
        assert!(root.join("plan.md").is_file());
        assert_eq!(
            reconcile(&root, &store, 1001).unwrap(),
            Pass::default(),
            "a second pass is a no-op"
        );

        // An edit in kludge rewrites the file.
        store
            .upsert(
                "n1",
                &note("Groceries", "milk\neggs\n", Some("home/lists"), 200),
            )
            .unwrap();
        let p = reconcile(&root, &store, 1002).unwrap();
        assert_eq!((p.written, p.from_disk), (1, 0));
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .ends_with("milk\neggs\n")
        );

        // An external edit updates the note.
        std::fs::write(
            &file,
            text.replace("milk\n", "oat milk\n")
                .replace("tags: [t]", "tags: [t, food]"),
        )
        .unwrap();
        touch(&file, 5000);
        let p = reconcile(&root, &store, 1003).unwrap();
        assert_eq!(p.from_disk, 1, "{p:?}");
        let n1 = get(&store, "n1").unwrap();
        assert_eq!(n1.body_md, "oat milk\n");
        assert_eq!(n1.tags, vec!["t", "food"]);
        assert_eq!(n1.updated_at, 5000, "the file's mtime");

        // Both changed since the last sync: both kept, the disk copy flagged.
        let mut mine = n1.clone();
        mine.body_md = "kludge side\n".into();
        mine.updated_at = 6000;
        store.upsert("n1", &mine).unwrap();
        let disk_text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("oat milk\n", "disk side\n");
        std::fs::write(&file, disk_text).unwrap();
        let p = reconcile(&root, &store, 7000).unwrap();
        assert_eq!(p.conflicts, 1, "{p:?}");
        let notes = store.list();
        let disk = notes
            .iter()
            .find(|(_, p)| p.title == "Groceries (disk)")
            .map(|(_, p)| p.clone())
            .expect("the (disk) copy");
        assert!(disk.conflict && disk.tags.contains(&"conflict".to_string()));
        assert_eq!(disk.body_md, "disk side\n");
        assert_eq!(
            get(&store, "n1").unwrap().body_md,
            "kludge side\n",
            "the note keeps its text"
        );
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .ends_with("kludge side\n")
        );
        assert!(
            root.join("home/lists/groceries-disk.md").is_file(),
            "the copy has a file too"
        );

        // A rename (and a category move) moves the file.
        let mut renamed = get(&store, "n1").unwrap();
        renamed.title = "Shopping".into();
        renamed.category = Some("errands".into());
        renamed.updated_at = 8000;
        store.upsert("n1", &renamed).unwrap();
        let p = reconcile(&root, &store, 8001).unwrap();
        assert_eq!(p.moved, 1, "{p:?}");
        assert!(!file.exists());
        assert!(root.join("errands/shopping.md").is_file());
        assert!(!root.join("home/lists/groceries.md").exists());

        // A note deleted in kludge: its file to .trash/.
        let plan = get(&store, "n2").unwrap();
        store.trash("n2", &plan, 9000).unwrap();
        let p = reconcile(&root, &store, 9001).unwrap();
        assert_eq!(p.trashed_files, 1);
        assert!(!root.join("plan.md").exists());
        assert!(root.join(".trash/plan.md").is_file());

        // A file deleted on disk: its note to the trash.
        std::fs::remove_file(root.join("errands/shopping.md")).unwrap();
        let p = reconcile(&root, &store, 9100).unwrap();
        assert_eq!(p.trashed_notes, 1, "{p:?}");
        assert!(get(&store, "n1").is_none());
        assert!(store.trash_list().iter().any(|e| e.id == "n1"));

        // A new file on disk: a new note, category from its folder.
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        std::fs::write(root.join("inbox/Idea.md"), "# Big idea\n\ntext\n").unwrap();
        let p = reconcile(&root, &store, 9200).unwrap();
        assert_eq!(p.created, 1, "{p:?}");
        let idea = store
            .list()
            .into_iter()
            .find(|(_, p)| p.title == "Big idea")
            .unwrap()
            .1;
        assert_eq!(idea.category.as_deref(), Some("inbox"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A missing vault folder syncs nothing (it must not trash every note).
    #[test]
    fn a_missing_vault_folder_trashes_nothing() {
        let root = vault("missing");
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        store.upsert("n1", &note("A", "a\n", None, 10)).unwrap();
        reconcile(&root, &store, 100).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(reconcile(&root, &store, 200).is_err());
        assert!(get(&store, "n1").is_some());
    }

    /// The watcher runs on a worker: an external edit lands in the store
    /// with no tab and no explicit pass.
    #[test]
    fn the_watcher_runs_on_a_worker() {
        let root = vault("watch");
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        store
            .upsert("n1", &note("Watched", "one\n", None, 10))
            .unwrap();
        let sync = VaultSync::start(root.clone(), store.clone());
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let file = root.join("watched.md");
        while sync.passes() == 0 || !file.is_file() {
            assert!(
                std::time::Instant::now() < deadline,
                "the first pass never ran"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let gen0 = sync.generation();
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("one\n", "two\n");
        std::fs::write(&file, text).unwrap();
        while get(&store, "n1").unwrap().body_md != "two\n" {
            assert!(
                std::time::Instant::now() < deadline,
                "the watcher never synced"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(sync.generation() > gen0, "sessions are told");
        assert!(
            sync.status()
                .1
                .unwrap_or_default()
                .contains("updated from disk")
        );
        drop(sync);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn paths_are_safe() {
        assert_eq!(category_dir(Some("a/../b:c/.hidden")), "a/b-c/hidden");
        let p = note("What? Now!", "", Some("x"), 1);
        assert_eq!(note_rel_path(&p, "abcdef123", false), "x/what-now.md");
        assert_eq!(note_rel_path(&p, "abcdef123", true), "x/what-now-abcdef.md");
    }
}
