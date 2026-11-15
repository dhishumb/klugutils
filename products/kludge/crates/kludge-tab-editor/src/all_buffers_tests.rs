//! `:wa` / `:wall`, `:wqa` / `:xa`, `:qa` / `:qa!` over every buffer the
//! tab holds (`all_buffers.rs`), in a pane or not.
use super::*;

struct Fx {
    tab: EditorTab,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-all-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = Registers::in_memory();
    Fx { tab, dir, _rt: rt }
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

fn esc(tab: &mut EditorTab) {
    tab.handle_event(&Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
}

/// Open `path` in the active pane and append `text` to its first line.
fn open_and_edit(tab: &mut EditorTab, path: &Path, text: &str) {
    tab.open_path(path);
    feed(tab, &format!("A{text}"));
    esc(tab);
}

/// The tab's status line and whether it is an error.
fn status(tab: &EditorTab) -> (String, bool) {
    let (msg, kind) = tab.status.clone().expect("a status line");
    (msg, matches!(kind, StatusKind::Error))
}

fn shown(tab: &EditorTab, path: &Path) -> bool {
    let Some(layout) = tab.layout.as_ref() else {
        return false;
    };
    iter_leaves(layout).any(|l| tab.buffers.get(l.buf).is_some_and(|b| b.path == path))
}

fn end_codes(tab: &mut EditorTab) -> Vec<i32> {
    std::iter::from_fn(|| tab.take_pending_action())
        .filter_map(|a| match a {
            TabAction::EndSession { code } => Some(code),
            _ => None,
        })
        .collect()
}

/// Two dirty files (neither in a pane once the scratch is up) and a dirty
/// scratch: `:wa` writes both files, leaves the scratch, and says so;
/// `:wall` is the same command.
#[test]
fn wa_writes_every_dirty_file_and_skips_the_scratch() {
    let mut f = fixture("wa");
    let (a, b) = (f.dir.join("a.txt"), f.dir.join("b.txt"));
    fs::write(&a, "one\n").unwrap();
    fs::write(&b, "two\n").unwrap();
    open_and_edit(&mut f.tab, &a, "A");
    open_and_edit(&mut f.tab, &b, "B");
    feed(&mut f.tab, ":enew\n");
    feed(&mut f.tab, "iscratch");
    esc(&mut f.tab);
    assert_eq!(f.tab.buffers.len(), 3);
    assert!(
        !shown(&f.tab, &a) && !shown(&f.tab, &b),
        "neither file is in a pane"
    );
    assert!(f.tab.buffers.iter().all(|b| b.dirty));

    feed(&mut f.tab, ":wa\n");
    assert_eq!(fs::read_to_string(&a).unwrap(), "oneA\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "twoB\n");
    assert_eq!(
        status(&f.tab),
        ("wrote 2 files, skipped 1 scratch".to_string(), false)
    );
    let scratch = f.tab.buffers.iter().find(|b| b.is_scratch()).unwrap();
    assert!(scratch.dirty, "the scratch is left as it was");
    assert!(
        f.tab
            .buffers
            .iter()
            .filter(|b| !b.is_scratch())
            .all(|b| !b.dirty),
        "the files are clean"
    );
    assert_eq!(f.tab.buffers.len(), 3, ":wa closes nothing");

    // `:wall`, and a clean tab has nothing to write.
    let a_idx = f.tab.buffers.iter().position(|x| x.path == a).unwrap();
    f.tab.switch_to_buffer(a_idx);
    feed(&mut f.tab, "Aa");
    esc(&mut f.tab);
    feed(&mut f.tab, ":wall\n");
    assert_eq!(fs::read_to_string(&a).unwrap(), "oneAa\n");
    assert_eq!(status(&f.tab).0, "wrote 1 file, skipped 1 scratch");
    feed(&mut f.tab, ":bd!\n");
    let scratch_idx = f.tab.buffers.iter().position(|x| x.is_scratch()).unwrap();
    f.tab.switch_to_buffer(scratch_idx);
    feed(&mut f.tab, ":bd!\n");
    feed(&mut f.tab, ":wa\n");
    assert_eq!(status(&f.tab), ("nothing to write".to_string(), false));
}

/// A write that fails (a directory now sits where the file was) is
/// reported and the other file is still written. (Both files in one
/// folder: a second folder would be another project root, and the open
/// would switch the auto-workspace.)
#[test]
fn a_failed_write_is_named_and_the_rest_still_land() {
    let mut f = fixture("wa-fail");
    let (gone, ok) = (f.dir.join("gone.txt"), f.dir.join("ok.txt"));
    fs::write(&gone, "g\n").unwrap();
    fs::write(&ok, "o\n").unwrap();
    open_and_edit(&mut f.tab, &gone, "1");
    open_and_edit(&mut f.tab, &ok, "2");
    assert_eq!(f.tab.buffers.len(), 2);
    fs::remove_file(&gone).unwrap();
    fs::create_dir(&gone).unwrap();

    feed(&mut f.tab, ":wa\n");
    assert_eq!(
        fs::read_to_string(&ok).unwrap(),
        "o2\n",
        "the other file is written"
    );
    let (msg, kind) = status(&f.tab);
    assert!(kind, "an error");
    assert!(msg.starts_with("wrote 1, failed 1: gone.txt: "), "{msg}");
    let g = f.tab.buffers.iter().find(|b| b.path == gone).unwrap();
    assert!(g.dirty, "the failed one keeps its edits");

    // `:wqa` with a failure closes nothing.
    feed(&mut f.tab, ":wqa\n");
    assert_eq!(f.tab.buffers.len(), 2);
    assert!(
        status(&f.tab)
            .0
            .starts_with("wrote 0, failed 1: gone.txt: ")
    );
}

/// `:qa` refuses while a buffer is dirty and closes nothing; `:qa!`
/// closes every buffer, writing nothing; `:qa` on clean buffers closes
/// them; `:wqa` writes, then closes.
#[test]
fn qa_refuses_a_dirty_buffer_qa_bang_and_wqa_close_all() {
    let mut f = fixture("qa");
    let (a, b) = (f.dir.join("a.txt"), f.dir.join("b.txt"));
    fs::write(&a, "one\n").unwrap();
    fs::write(&b, "two\n").unwrap();
    f.tab.open_path(&a);
    open_and_edit(&mut f.tab, &b, "B");
    feed(&mut f.tab, ":qa\n");
    assert_eq!(f.tab.buffers.len(), 2, "refused");
    assert!(f.tab.layout.is_some());
    assert_eq!(
        status(&f.tab),
        (
            "1 buffer has unsaved edits: :wqa writes, :qa! discards".to_string(),
            true
        )
    );
    feed(&mut f.tab, ":qa!\n");
    assert!(f.tab.buffers.is_empty() && f.tab.layout.is_none());
    assert_eq!(fs::read_to_string(&b).unwrap(), "two\n", "nothing written");

    // Like `:q!` outside an edit session, the discarded text stays in the
    // shared store: re-opening `b` finds it, dirty. `:wqa` writes it.
    f.tab.open_path(&a);
    open_and_edit(&mut f.tab, &b, "b");
    assert!(f.tab.buffers.iter().any(|x| x.path == b && x.dirty));
    feed(&mut f.tab, ":wqa\n");
    assert!(f.tab.buffers.is_empty() && f.tab.layout.is_none());
    assert_eq!(fs::read_to_string(&b).unwrap(), "twoBb\n");
    assert_eq!(status(&f.tab).0, "wrote 1 file");

    // Clean buffers: `:qall` closes them.
    f.tab.open_path(&a);
    f.tab.open_path(&b);
    feed(&mut f.tab, ":qall\n");
    assert!(f.tab.buffers.is_empty(), "clean buffers close");

    open_and_edit(&mut f.tab, &a, "A");
    open_and_edit(&mut f.tab, &b, "B");
    feed(&mut f.tab, ":wqa\n");
    assert!(f.tab.buffers.is_empty() && f.tab.layout.is_none());
    assert_eq!(fs::read_to_string(&a).unwrap(), "oneA\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "twoBbB\n");
    assert_eq!(status(&f.tab).0, "wrote 2 files");

    // `:xa` refuses to close over a dirty scratch.
    f.tab.open_path(&a);
    feed(&mut f.tab, ":enew\n");
    feed(&mut f.tab, "ix");
    esc(&mut f.tab);
    feed(&mut f.tab, ":xa\n");
    assert_eq!(f.tab.buffers.len(), 2, "nothing closed");
    assert!(status(&f.tab).1, "an error");
}

/// The quit confirm's names (`Tab::unsaved_buffers`): the dirty buffers
/// only, a file by its name, a scratch by its `[label]`, in buffer order.
#[test]
fn unsaved_buffers_name_the_dirty_files_and_scratches() {
    use kludge_tab_api::Tab;
    let mut f = fixture("unsaved");
    let (a, b) = (f.dir.join("a.txt"), f.dir.join("b.txt"));
    fs::write(&a, "one\n").unwrap();
    fs::write(&b, "two\n").unwrap();
    assert!(f.tab.unsaved_buffers().is_empty());
    f.tab.open_path(&a);
    open_and_edit(&mut f.tab, &b, "B");
    assert_eq!(f.tab.unsaved_buffers(), vec!["b.txt".to_string()]);
    feed(&mut f.tab, ":enew\n");
    feed(&mut f.tab, "ix");
    esc(&mut f.tab);
    let names = f.tab.unsaved_buffers();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0], "b.txt");
    assert!(
        names[1].starts_with('[') && names[1].ends_with(']'),
        "{names:?}"
    );
    // `quit_all` is `:qa`: refused while dirty, nothing closed.
    f.tab.quit_all();
    assert_eq!(f.tab.buffers.len(), 3);
    assert_eq!(
        status(&f.tab),
        (
            "2 buffers have unsaved edits: :wqa writes, :qa! discards".to_string(),
            true
        )
    );
}

/// An edit session (`kludge <file>` as `$GIT_EDITOR`): `:wqa` writes every
/// file and ends it with 0; `:qa!` ends it with 0 too, like `:q!`.
#[test]
fn wqa_and_qa_bang_end_an_edit_session_with_zero() {
    let mut f = fixture("edit");
    let (a, b) = (f.dir.join("a.txt"), f.dir.join("b.txt"));
    fs::write(&a, "one\n").unwrap();
    fs::write(&b, "two\n").unwrap();
    f.tab.set_edit_session(true);
    open_and_edit(&mut f.tab, &a, "A");
    open_and_edit(&mut f.tab, &b, "B");
    f.tab.set_edit_set(vec![a.clone(), b.clone()]);
    assert!(end_codes(&mut f.tab).is_empty());
    feed(&mut f.tab, ":wqa\n");
    assert_eq!(end_codes(&mut f.tab), vec![0]);
    assert_eq!(fs::read_to_string(&a).unwrap(), "oneA\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "twoB\n");

    let mut g = fixture("edit-bang");
    let c = g.dir.join("c.txt");
    fs::write(&c, "three\n").unwrap();
    g.tab.set_edit_session(true);
    open_and_edit(&mut g.tab, &c, "C");
    g.tab.set_edit_set(vec![c.clone()]);
    feed(&mut g.tab, ":qa\n");
    assert!(end_codes(&mut g.tab).is_empty(), "dirty: refused");
    feed(&mut g.tab, ":qa!\n");
    assert_eq!(end_codes(&mut g.tab), vec![0]);
    assert_eq!(fs::read_to_string(&c).unwrap(), "three\n");
}
