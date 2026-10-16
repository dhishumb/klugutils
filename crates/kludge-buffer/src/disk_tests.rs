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

/// Unsaved edits survive a change on disk (reported once); `:e!` then
/// takes the file's text and drops them.
#[test]
fn a_dirty_buffer_keeps_its_edits_and_e_bang_reloads() {
    let e = env("dirty");
    let (path, mut b) = open(&e, "a.txt", "alpha\nbeta\n", None);
    feed(&mut b, "x");
    assert!(b.has_unsaved_changes());
    let edited = b.text();
    rewrite(&path, "alpha\nbeta\ngamma\n", 2);
    assert_eq!(b.check_disk(), DiskChange::ChangedWhileDirty);
    assert_eq!(b.text(), edited);
    assert_eq!(b.check_disk(), DiskChange::None, "reported once");
    feed(&mut b, ":e!\n");
    assert_eq!(b.text(), "alpha\nbeta\ngamma\n");
    assert!(!b.has_unsaved_changes());
    let status = b.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(status.contains("reloaded"), "{status}");
    assert_eq!(b.check_disk(), DiskChange::None);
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
