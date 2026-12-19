//! `Buffer::check_disk` / `:e!` (plan 5.0.1 E): a clean buffer follows
//! the file, a dirty one keeps its edits, our own `:w` is no change, a
//! deleted file keeps the text, a second view pulls a reload through the
//! shared store - and an unchanged stat never reads the file.
use super::*;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, SystemTime};

struct Env {
    lsp: kludge_lsp::LspManager,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn env(name: &str) -> Env {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut lsp = kludge_lsp::LspManager::new(rt.handle().clone());
    lsp.set_spec_override(Some(kludge_lsp::ServerSpec {
        language_id: "none",
        program: "kludge-no-such-language-server",
        args: &[],
        root_markers: &[],
    }));
    let dir = std::env::temp_dir().join(format!("kludge-disk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Env { lsp, dir, _rt: rt }
}

/// Rewrite `path` with `text`, its mtime `secs` after the old one (so the
/// stamp moves on every filesystem's mtime resolution).
fn rewrite(path: &Path, text: &str, secs: i64) {
    let old = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::now());
    std::fs::write(path, text).unwrap();
    let t = if secs >= 0 {
        old + Duration::from_secs(secs as u64)
    } else {
        old - Duration::from_secs((-secs) as u64)
    };
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn feed(b: &mut Buffer, keys: &str) {
    for c in keys.chars() {
        let k = match c {
            '\n' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            c if c.is_uppercase() => KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT),
            c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        };
        b.handle_event(&Event::Key(k));
    }
}

fn open(e: &Env, name: &str, text: &str, docs: Option<SharedDocs>) -> (PathBuf, Buffer) {
    let path = e.dir.join(name);
    std::fs::write(&path, text).unwrap();
    let b = Buffer::open(&e.lsp, path.clone(), docs).unwrap();
    (path, b)
}

/// Two lines added at the top in another editor: a clean buffer shows
/// them, the cursor stays where it was; the next check is quiet.
#[test]
fn a_clean_buffer_follows_the_disk() {
    let e = env("clean");
    let (path, mut b) = open(&e, "a.env", "A=1\nB=2\nC=3\n", None);
    b.editor.cursor = edtui::Index2::new(2, 1);
    assert_eq!(b.check_disk(), DiskChange::None);
    rewrite(&path, "HOST=x\nPORT=y\nA=1\nB=2\nC=3\n", 2);
    assert_eq!(b.check_disk(), DiskChange::Reloaded);
    assert_eq!(b.text(), "HOST=x\nPORT=y\nA=1\nB=2\nC=3\n");
    assert_eq!((b.editor.cursor.row, b.editor.cursor.col), (2, 1));
    assert!(!b.has_unsaved_changes());
    assert_eq!(b.check_disk(), DiskChange::None, "reported once");
    // A shorter file: the cursor is clamped.
    b.editor.cursor = edtui::Index2::new(4, 0);
    rewrite(&path, "X=1\n", 2);
    assert_eq!(b.check_disk(), DiskChange::Reloaded);
    assert!(b.editor.cursor.row <= 1);
}

/// With the stat unchanged the file is not read: new text of the same
/// length under the old mtime stays unseen.
#[test]
fn an_unchanged_stat_reads_nothing() {
    let e = env("stat");
    let (path, mut b) = open(&e, "a.txt", "one\n", None);
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "two\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    assert_eq!(b.check_disk(), DiskChange::None);
    assert_eq!(b.text(), "one\n", "the file was not read");
}

/// Unsaved edits survive a change on disk where they are (reported
/// once); `:e!` then takes the file's text and drops them.
#[test]
fn a_dirty_buffer_keeps_its_edits_and_e_bang_reloads() {
    let e = env("dirty");
    let (path, mut b) = open(&e, "a.txt", "alpha\nbeta\n", None);
    feed(&mut b, "x");
    assert!(b.has_unsaved_changes());
    let edited = b.text();
    // Their change touches our edited row: nothing merged.
    rewrite(&path, "ALPHA\nbeta\ngamma\n", 2);
    assert_eq!(b.check_disk(), DiskChange::ChangedWhileDirty);
    assert_eq!(b.text(), edited);
    assert_eq!(b.check_disk(), DiskChange::None, "reported once");
    feed(&mut b, ":e!\n");
    assert_eq!(b.text(), "ALPHA\nbeta\ngamma\n");
    assert!(!b.has_unsaved_changes());
    let status = b.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(status.contains("reloaded"), "{status}");
    assert_eq!(b.check_disk(), DiskChange::None);
}

/// The owner's case: a dirty buffer whose file another program changed
/// elsewhere. Their lines arrive, ours stay unsaved, the cursor stays on
/// its line, and `u` gives the buffer from before the merge back.
#[test]
fn a_dirty_buffer_merges_changes_clear_of_its_edits() {
    let e = env("merge");
    let (path, mut b) = open(&e, "a.py", "a = 1\nb = 2\nc = 3\nd = 4\n", None);
    b.editor.cursor = edtui::Index2::new(3, 0);
    feed(&mut b, "x");
    assert_eq!(b.text(), "a = 1\nb = 2\nc = 3\n = 4\n");
    rewrite(&path, "import os\na = 1\nb = 2\nc = 3\nd = 4\n", 2);
    assert_eq!(b.check_disk(), DiskChange::Merged(1));
    assert_eq!(b.text(), "import os\na = 1\nb = 2\nc = 3\n = 4\n");
    assert!(b.has_unsaved_changes(), "our edit is still unsaved");
    assert_eq!(b.editor.cursor.row, 4, "the cursor stays on its line");
    assert_eq!(b.check_disk(), DiskChange::None, "reported once");
    feed(&mut b, "u");
    assert_eq!(
        b.text(),
        "a = 1\nb = 2\nc = 3\n = 4\n",
        "u undoes the merge"
    );
    assert!(b.has_unsaved_changes());
    // Redo, then `:w` writes both; the file is the baseline again.
    feed(&mut b, "U:w\n");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "import os\na = 1\nb = 2\nc = 3\n = 4\n"
    );
    assert!(!b.has_unsaved_changes());
    assert_eq!(b.check_disk(), DiskChange::None);
}

/// A CRLF file: the buffer holds `\n`, the merge compares line by line,
/// not line ending by line ending.
#[test]
fn a_crlf_file_merges_line_by_line() {
    let e = env("crlf");
    let (path, mut b) = open(&e, "a.txt", "one\r\ntwo\r\nthree\r\nfour\r\n", None);
    feed(&mut b, "x");
    assert_eq!(b.text(), "ne\ntwo\nthree\nfour\n");
    rewrite(&path, "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\n", 2);
    assert_eq!(b.check_disk(), DiskChange::Merged(1));
    assert_eq!(b.text(), "ne\ntwo\nthree\nfour\nfive\n");
    // Only the line endings rewritten: nothing to merge, nothing said.
    rewrite(&path, "one\ntwo\nthree\nfour\nfive\n", 2);
    assert_eq!(b.check_disk(), DiskChange::None);
    assert_eq!(b.text(), "ne\ntwo\nthree\nfour\nfive\n");
    assert!(b.has_unsaved_changes());
}

/// Two views of one dirty document: the one that checks first merges and
/// publishes; the other adopts the merged text and its base, so its own
/// check finds nothing left to merge (no change taken twice). A view
/// opened afterwards joins with the same base.
#[test]
fn a_second_view_takes_the_merge_once() {
    let e = env("merge-shared");
    let docs = crate::new_shared_docs();
    let (path, mut a) = open(&e, "a.txt", "1\n2\n3\n4\n5\n", Some(docs.clone()));
    let mut b = Buffer::open(&e.lsp, path.clone(), Some(docs.clone())).unwrap();
    feed(&mut a, "x");
    assert!(b.sync_shared());
    assert_eq!(b.text(), "\n2\n3\n4\n5\n");
    rewrite(&path, "1\n2\n3\n4\n5\n6\n", 2);
    assert_eq!(a.check_disk(), DiskChange::Merged(1));
    assert!(b.sync_shared());
    assert_eq!(b.text(), "\n2\n3\n4\n5\n6\n");
    assert_eq!(
        b.original_text, "1\n2\n3\n4\n5\n6\n",
        "the merge's base came along"
    );
    assert!(b.has_unsaved_changes());
    assert_eq!(
        b.check_disk(),
        DiskChange::None,
        "the merge is not taken twice"
    );
    assert_eq!(b.text(), "\n2\n3\n4\n5\n6\n");
    let mut c = Buffer::open(&e.lsp, path.clone(), Some(docs.clone())).unwrap();
    assert_eq!(c.text(), "\n2\n3\n4\n5\n6\n");
    assert_eq!(c.original_text, "1\n2\n3\n4\n5\n6\n");
    assert_eq!(c.check_disk(), DiskChange::None);
    assert_eq!(c.text(), "\n2\n3\n4\n5\n6\n");
    // The file moved on before a view joins: its first check merges it.
    rewrite(&path, "1\n2\n3\n4\n5\n6\n7\n", 2);
    let mut d = Buffer::open(&e.lsp, path.clone(), Some(docs)).unwrap();
    assert_eq!(d.check_disk(), DiskChange::Merged(1));
    assert_eq!(d.text(), "\n2\n3\n4\n5\n6\n7\n");
}

/// Our own `:w` is not a change on disk, nor is a touch.
#[test]
fn our_own_write_is_not_a_change() {
    let e = env("own");
    let (path, mut b) = open(&e, "a.txt", "one\n", None);
    feed(&mut b, "x:w\n");
    assert!(!b.has_unsaved_changes());
    assert_eq!(b.check_disk(), DiskChange::None);
    let text = std::fs::read_to_string(&path).unwrap();
    rewrite(&path, &text, 2);
    assert_eq!(b.check_disk(), DiskChange::None, "a touch");
    assert_eq!(b.text(), "ne\n");
}

/// A deleted file keeps the text (reported once); recreated, it is
/// followed again.
#[test]
fn a_deleted_file_keeps_the_text() {
    let e = env("deleted");
    let (path, mut b) = open(&e, "a.txt", "keep me\n", None);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(b.check_disk(), DiskChange::Deleted);
    assert_eq!(b.check_disk(), DiskChange::None);
    assert_eq!(b.text(), "keep me\n");
    std::fs::write(&path, "back\n").unwrap();
    assert_eq!(b.check_disk(), DiskChange::Reloaded);
    assert_eq!(b.text(), "back\n");
}

/// A second view of the file (another session, the same shared store)
/// pulls the reload through `sync_shared`.
#[test]
fn a_second_view_sees_the_reload() {
    let e = env("shared");
    let docs = crate::new_shared_docs();
    let (path, mut a) = open(&e, "a.txt", "old\n", Some(docs.clone()));
    let mut b = Buffer::open(&e.lsp, path.clone(), Some(docs)).unwrap();
    rewrite(&path, "new text\n", 2);
    assert_eq!(a.check_disk(), DiskChange::Reloaded);
    assert!(b.sync_shared());
    assert_eq!(b.text(), "new text\n");
    assert!(!b.has_unsaved_changes());
    // Its own check then finds the text it already has.
    assert_eq!(b.check_disk(), DiskChange::None);
}

/// Scratch and host-persisted buffers follow no file.
#[test]
fn scratch_buffers_follow_nothing() {
    let mut s = Buffer::scratch_with_text("[s]".into(), "x", None);
    assert_eq!(s.check_disk(), DiskChange::None);
    let mut n = Buffer::scratch_host_persisted("[note]".into(), "x".into());
    assert_eq!(n.check_disk(), DiskChange::None);
    feed(&mut n, ":e!\n");
    assert_eq!(n.text(), "x");
}

/// A view closing counts itself out of the shared store: the last view
/// of a clean file releases its entry, and opening it again shows the
/// file; a dirty file's entry survives every view closing, and the next
/// open shows the unsaved text.
#[test]
fn closing_the_last_view_releases_a_clean_entry_and_keeps_unsaved_work() {
    let e = env("close");
    let docs = crate::shared::new_shared_docs();
    let (clean, one) = open(&e, "clean.txt", "on disk\n", Some(docs.clone()));
    let two = Buffer::open(&e.lsp, clean.clone(), Some(docs.clone())).unwrap();
    drop(one);
    assert!(
        docs.lock().unwrap().snapshot(&clean).is_some(),
        "a view is left"
    );
    drop(two);
    assert!(docs.lock().unwrap().snapshot(&clean).is_none());
    let again = Buffer::open(&e.lsp, clean.clone(), Some(docs.clone())).unwrap();
    assert_eq!(again.text(), "on disk\n");

    let (dirty, mut d) = open(&e, "dirty.txt", "a\n", Some(docs.clone()));
    feed(&mut d, "ix");
    assert!(d.has_unsaved_changes());
    drop(d);
    let back = Buffer::open(&e.lsp, dirty, Some(docs.clone())).unwrap();
    assert_eq!(back.text(), "xa\n");
    assert!(back.has_unsaved_changes());
}
