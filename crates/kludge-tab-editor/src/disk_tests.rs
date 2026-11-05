//! A file changed on disk while it is open (plan 5.0.1 E), through the
//! tab's `poll`: a clean buffer reloads and says so, a dirty one keeps
//! its edits and names `:e!`, `:e!` reloads, our own `:w` is quiet, and a
//! second session on the same shared documents pulls the reload.
use super::*;
use std::time::{Duration, SystemTime};

struct Fx {
    tab: EditorTab,
    docs: SharedDocs,
    dir: PathBuf,
    rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn new_tab(rt: &tokio::runtime::Runtime, dir: &Path, docs: SharedDocs) -> EditorTab {
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        None,
        SessionCtx::new(dir.to_path_buf(), "sh".into()),
        docs,
    );
    tab.registers = Registers::in_memory();
    tab
}

fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-disk-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let docs = kludge_buffer::new_shared_docs();
    let tab = new_tab(&rt, &dir, docs.clone());
    Fx { tab, docs, dir, rt }
}

/// `text` into `path`, the mtime 2 s past the old one.
fn rewrite(path: &Path, text: &str) {
    let old = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::now());
    fs::write(path, text).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old + Duration::from_secs(2))
        .unwrap();
}

fn feed(tab: &mut EditorTab, keys: &str) {
    for c in keys.chars() {
        let k = match c {
            '\n' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            c if c.is_ascii_uppercase() => KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT),
            c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        };
        tab.handle_event(&Event::Key(k));
    }
}

/// `poll` with the once-a-second check due now (the test owns the clock).
fn poll_now(tab: &mut EditorTab) -> bool {
    tab.disk_check_at = None;
    tab.poll()
}

fn text(tab: &EditorTab) -> String {
    tab.active_buffer().map(|b| b.text()).unwrap_or_default()
}

fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

/// A dirty secret file (`.env`) goes to a chat turn as its path and a
/// line, never its text; an ordinary dirty file's text goes.
#[test]
fn a_dirty_secret_files_text_stays_out_of_the_chat_context() {
    let mut fx = fixture("secret-ctx");
    let body_of = |tab: &EditorTab| match tab.chat_context().unwrap().attachments.first() {
        Some(Attachment::Text { body, .. }) => body.clone(),
        _ => panic!("no dirty-buffer attachment"),
    };
    let secret = fx.dir.join(".env");
    fs::write(&secret, "API_KEY=sk-fake-1\n").unwrap();
    fx.tab.open_or_focus(secret);
    feed(&mut fx.tab, "x");
    assert_eq!(body_of(&fx.tab), kludge_storage::SECRET_FILE_WITHHELD);
    let plain = fx.dir.join("app.txt");
    fs::write(&plain, "hello\n").unwrap();
    fx.tab.open_or_focus(plain);
    feed(&mut fx.tab, "x");
    assert_eq!(body_of(&fx.tab), "ello\n");
}

#[test]
fn a_file_changed_on_disk_reloads_or_warns() {
    let mut fx = fixture("reload");
    let path = fx.dir.join("app.env");
    fs::write(&path, "A=1\nB=2\n").unwrap();
    fx.tab.open_or_focus(path.clone());
    fx.tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(1, 0);
    poll_now(&mut fx.tab);

    // Clean: two lines added at the top elsewhere show up; the cursor
    // stays on its row.
    rewrite(&path, "HOST=x\nPORT=y\nA=1\nB=2\n");
    assert!(poll_now(&mut fx.tab), "a reload asks for a redraw");
    assert_eq!(text(&fx.tab), "HOST=x\nPORT=y\nA=1\nB=2\n");
    assert_eq!(status(&fx.tab), "reloaded app.env (changed on disk)");
    assert_eq!(fx.tab.cursor(), Some((1, 0)));
    // Not yet due: nothing is checked (one stat a second).
    rewrite(&path, "Z=9\n");
    fx.tab.disk_check_at = Some(std::time::Instant::now());
    fx.tab.poll();
    assert_eq!(text(&fx.tab), "HOST=x\nPORT=y\nA=1\nB=2\n");
    poll_now(&mut fx.tab);
    assert_eq!(text(&fx.tab), "Z=9\n");

    // Dirty: the edits stay, the status names `:e!`.
    feed(&mut fx.tab, "ggx");
    let edited = text(&fx.tab);
    assert_eq!(edited, "=9\n");
    rewrite(&path, "Z=10\n");
    poll_now(&mut fx.tab);
    assert_eq!(text(&fx.tab), edited);
    assert_eq!(
        status(&fx.tab),
        "app.env changed on disk: :e! reloads (your edits go), :w overwrites"
    );
    // `:e!` reloads, dropping them.
    feed(&mut fx.tab, ":e!\n");
    assert_eq!(text(&fx.tab), "Z=10\n");
    assert!(!fx.tab.active_buffer().unwrap().has_unsaved_changes());

    // Our own `:w` is not a change.
    feed(&mut fx.tab, "ggx:w\n");
    fx.tab.status = None;
    poll_now(&mut fx.tab);
    assert_eq!(status(&fx.tab), "");
    assert_eq!(fs::read_to_string(&path).unwrap(), "=10\n");

    // Deleted: the text stays.
    fs::remove_file(&path).unwrap();
    poll_now(&mut fx.tab);
    assert_eq!(
        status(&fx.tab),
        "app.env was deleted on disk (:w recreates it)"
    );
    assert_eq!(text(&fx.tab), "=10\n");
}

/// Two sessions on one file: the one whose check runs reloads and
/// publishes; the other pulls the text through the shared store.
#[test]
fn a_second_session_sees_the_reload() {
    let mut fx = fixture("two");
    let path = fx.dir.join("b.txt");
    fs::write(&path, "one\n").unwrap();
    fx.tab.open_or_focus(path.clone());
    let mut other = new_tab(&fx.rt, &fx.dir, fx.docs.clone());
    other.open_or_focus(path.clone());
    other.disk_check_at = Some(std::time::Instant::now() + Duration::from_secs(3600));
    rewrite(&path, "two\n");
    poll_now(&mut fx.tab);
    assert_eq!(text(&fx.tab), "two\n");
    assert!(other.poll(), "the shared store's change is a redraw");
    assert_eq!(text(&other), "two\n");
    assert!(!other.active_buffer().unwrap().has_unsaved_changes());
}

/// The owner's case through the tab: a dirty buffer whose file another
/// writer changed elsewhere in the file. The external lines appear, the
/// edit stays unsaved, the status names the count, `u` undoes the merge.
#[test]
fn a_dirty_buffer_merges_an_external_change() {
    let mut fx = fixture("merge");
    let path = fx.dir.join("app.py");
    fs::write(
        &path,
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
    )
    .unwrap();
    fx.tab.open_or_focus(path.clone());
    poll_now(&mut fx.tab);
    // Our edit: the last line.
    feed(&mut fx.tab, "Gk$x");
    let ours = "def a():\n    return 1\n\n\ndef b():\n    return \n";
    assert_eq!(text(&fx.tab), ours);
    // Theirs: an import at the top.
    rewrite(
        &path,
        "import os\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n",
    );
    assert!(poll_now(&mut fx.tab), "a merge asks for a redraw");
    assert_eq!(
        text(&fx.tab),
        "import os\n\ndef a():\n    return 1\n\n\ndef b():\n    return \n"
    );
    assert_eq!(
        status(&fx.tab),
        "merged 1 change(s) from disk into app.py (u undoes)"
    );
    assert!(
        fx.tab.active_buffer().unwrap().has_unsaved_changes(),
        "our edit is still unsaved"
    );
    assert_eq!(
        fx.tab.cursor().map(|c| c.0),
        Some(7),
        "the cursor stays on its line"
    );
    feed(&mut fx.tab, "u");
    assert_eq!(
        text(&fx.tab),
        ours,
        "u gives the buffer from before the merge back"
    );
    assert!(fx.tab.active_buffer().unwrap().has_unsaved_changes());
}

/// An overlapping change: the edits stay, the existing warning.
#[test]
fn an_overlapping_change_keeps_the_edits_and_warns() {
    let mut fx = fixture("overlap");
    let path = fx.dir.join("c.txt");
    fs::write(&path, "one\ntwo\nthree\n").unwrap();
    fx.tab.open_or_focus(path.clone());
    feed(&mut fx.tab, "jx");
    assert_eq!(text(&fx.tab), "one\nwo\nthree\n");
    rewrite(&path, "one\nTWO\nthree\n");
    poll_now(&mut fx.tab);
    assert_eq!(text(&fx.tab), "one\nwo\nthree\n");
    assert_eq!(
        status(&fx.tab),
        "c.txt changed on disk: :e! reloads (your edits go), :w overwrites"
    );
}

/// Bare `:e` is vim's: the file again when nothing is unsaved, else the
/// way to choose.
#[test]
fn bare_e_reloads_a_clean_buffer_and_refuses_a_dirty_one() {
    let mut fx = fixture("bare-e");
    let path = fx.dir.join("d.txt");
    fs::write(&path, "first\n").unwrap();
    fx.tab.open_or_focus(path.clone());
    // Changed before the once-a-second check got to it: `:e` reads it.
    rewrite(&path, "second\n");
    fx.tab.disk_check_at = Some(std::time::Instant::now());
    feed(&mut fx.tab, ":e\n");
    assert_eq!(text(&fx.tab), "second\n");
    assert!(
        status(&fx.tab).contains("reloaded from disk"),
        "{}",
        status(&fx.tab)
    );
    feed(&mut fx.tab, "x");
    rewrite(&path, "third\n");
    feed(&mut fx.tab, ":edit\n");
    assert_eq!(text(&fx.tab), "econd\n", "the edits stay");
    assert_eq!(
        status(&fx.tab),
        "d.txt has unsaved edits: :e! reloads, :w writes"
    );
    feed(&mut fx.tab, ":e!\n");
    assert_eq!(text(&fx.tab), "third\n");
}

/// Two sessions with the file open and dirty in the shared store: the
/// session whose check runs merges and publishes; the other gets the
/// merged text through `sync_shared` and does not merge it again.
#[test]
fn a_second_session_gets_the_merge_once() {
    let mut fx = fixture("two-merge");
    let path = fx.dir.join("e.txt");
    fs::write(&path, "1\n2\n3\n4\n5\n").unwrap();
    fx.tab.open_or_focus(path.clone());
    let mut other = new_tab(&fx.rt, &fx.dir, fx.docs.clone());
    other.open_or_focus(path.clone());
    other.disk_check_at = Some(std::time::Instant::now() + Duration::from_secs(3600));
    feed(&mut fx.tab, "x");
    assert!(other.poll());
    assert_eq!(text(&other), "\n2\n3\n4\n5\n");
    rewrite(&path, "1\n2\n3\n4\n5\n6\n");
    poll_now(&mut fx.tab);
    assert_eq!(text(&fx.tab), "\n2\n3\n4\n5\n6\n");
    assert!(other.poll(), "the shared store's change is a redraw");
    assert_eq!(text(&other), "\n2\n3\n4\n5\n6\n");
    assert!(other.active_buffer().unwrap().has_unsaved_changes());
    other.status = None;
    poll_now(&mut other);
    assert_eq!(
        text(&other),
        "\n2\n3\n4\n5\n6\n",
        "not merged a second time"
    );
    assert_eq!(status(&other), "");
}

/// The cadence's cost: `check_disk_changes` with 20 open buffers whose
/// files did not change (one `stat` each).
/// `cargo test --release -p kludge-tab-editor check_disk_probe -- --ignored --nocapture`
#[test]
#[ignore]
fn check_disk_probe_twenty_unchanged_buffers() {
    let mut fx = fixture("probe");
    for i in 0..20 {
        let p = fx.dir.join(format!("f{i}.rs"));
        fs::write(&p, format!("fn f{i}() {{}}\n").repeat(500)).unwrap();
        fx.tab.open_or_focus(p);
    }
    assert_eq!(fx.tab.buffers.len(), 20);
    let runs = 2000u32;
    let t0 = std::time::Instant::now();
    for _ in 0..runs {
        fx.tab.disk_check_at = None;
        assert!(!fx.tab.check_disk_changes());
    }
    let per = t0.elapsed() / runs;
    println!("PROBE check_disk_changes, 20 unchanged buffers: {per:?} per check (once a second)");
}
