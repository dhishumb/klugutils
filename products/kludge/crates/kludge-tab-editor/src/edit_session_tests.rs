//! Which opens index (a project root only, with `[coder] auto_index`, never
//! in an edit session) and how an edit session ends (`edit_session.rs`).
use super::*;

struct Fx {
    tab: EditorTab,
    kv: Arc<kludge_storage::SqliteStore>,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str, config: Config) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-edit-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(config),
        kv.clone(),
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = Registers::in_memory();
    Fx {
        tab,
        kv,
        dir,
        _rt: rt,
    }
}

/// `dir/repo` with a `.git` and `dir/plain` without, one file in each.
fn layout(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    let in_repo = repo.join("src/a.txt");
    fs::write(&in_repo, "one\n").unwrap();
    fs::create_dir_all(dir.join("plain")).unwrap();
    let plain = dir.join("plain/b.txt");
    fs::write(&plain, "two\n").unwrap();
    (repo, in_repo, plain)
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

/// Every action the tab has queued.
fn drain(tab: &mut EditorTab) -> Vec<TabAction> {
    std::iter::from_fn(|| tab.take_pending_action()).collect()
}

fn index_roots(actions: &[TabAction]) -> Vec<PathBuf> {
    actions
        .iter()
        .filter_map(|a| match a {
            TabAction::IndexProject(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn end_codes(actions: &[TabAction]) -> Vec<i32> {
    actions
        .iter()
        .filter_map(|a| match a {
            TabAction::EndSession { code } => Some(*code),
            _ => None,
        })
        .collect()
}

/// A file in a git repo indexes the repo; a file in a folder with no
/// marker (the fallback root: `~` for `~/.zshrc`) indexes nothing.
#[test]
fn only_a_project_root_is_indexed() {
    let mut f = fixture("roots", Config::default());
    let (repo, in_repo, plain) = layout(&f.dir);
    f.tab.open_path(&in_repo);
    assert_eq!(
        index_roots(&drain(&mut f.tab)),
        vec![fs::canonicalize(&repo).unwrap()],
        "the repo"
    );
    f.tab.open_path(&plain);
    assert!(
        index_roots(&drain(&mut f.tab)).is_empty(),
        "a fallback root is never indexed"
    );
    assert_eq!(f.tab.buffers.len(), 1, "the switch still happened");
}

/// `[coder] auto_index = false`: not even the repo; a reload turns it
/// back on.
#[test]
fn auto_index_off_posts_no_index() {
    let mut config = Config::default();
    config.coder.auto_index = false;
    let mut f = fixture("auto-off", config);
    let (repo, in_repo, _) = layout(&f.dir);
    f.tab.open_path(&in_repo);
    assert!(index_roots(&drain(&mut f.tab)).is_empty());
    f.tab.config_changed(&Arc::new(Config::default()));
    let other = repo.join("../other");
    fs::create_dir_all(other.join(".git")).unwrap();
    fs::write(other.join("c.txt"), "three\n").unwrap();
    f.tab.open_path(&other.join("c.txt"));
    assert_eq!(
        index_roots(&drain(&mut f.tab)).len(),
        1,
        "on again after the reload"
    );
}

/// An edit session over two files: nothing indexed, the project's
/// auto-workspace neither loaded nor written, `:wq` on one keeps the
/// session, `:q` on the last ends it with 0; a buffer opened meanwhile
/// does not keep it alive.
#[test]
fn an_edit_session_ends_when_its_last_file_closes() {
    let mut f = fixture("ends", Config::default());
    let (repo, in_repo, plain) = layout(&f.dir);
    let root = fs::canonicalize(&repo).unwrap();
    // The owner's real workspace for the repo: another file open there.
    let saved = repo.join("src/saved.txt");
    fs::write(&saved, "saved\n").unwrap();
    {
        let mut normal = fixture("ends-normal", Config::default());
        normal.tab.kv = Some(f.kv.clone() as Arc<dyn KvStore>);
        normal.tab.open_path(&saved);
        normal.tab.checkpoint();
    }
    let key = auto_workspace_name(&root);
    let before =
        f.kv.get(WORKSPACES_TREE, key.as_bytes())
            .unwrap()
            .expect("a saved workspace");

    f.tab.set_edit_session(true);
    f.tab.open_path(&in_repo);
    f.tab.open_path(&plain);
    f.tab.set_edit_set(vec![in_repo.clone(), plain.clone()]);
    assert_eq!(
        f.tab.buffers.len(),
        2,
        "the requested files only, no workspace loaded"
    );
    let actions = drain(&mut f.tab);
    assert!(
        index_roots(&actions).is_empty(),
        "an edit session indexes nothing"
    );
    assert!(end_codes(&actions).is_empty());

    // `:e` another file: not part of the edit set.
    let extra = f.dir.join("plain/extra.txt");
    fs::write(&extra, "x\n").unwrap();
    feed(&mut f.tab, &format!(":e {}\n", extra.display()));
    assert_eq!(f.tab.buffers.len(), 3);
    feed(&mut f.tab, ":b 0\n");
    feed(&mut f.tab, "Ahi");
    esc(&mut f.tab);
    feed(&mut f.tab, ":wq\n");
    assert_eq!(fs::read_to_string(&in_repo).unwrap(), "onehi\n");
    assert!(
        end_codes(&drain(&mut f.tab)).is_empty(),
        ":wq on one of two keeps the session"
    );
    f.tab.poll();
    f.tab.checkpoint();

    // The last edit-set file goes: the session ends, though `extra` is open.
    let plain_idx = f.tab.buffers.iter().position(|b| b.path == plain).unwrap();
    f.tab.switch_to_buffer(plain_idx);
    feed(&mut f.tab, ":q\n");
    assert_eq!(end_codes(&drain(&mut f.tab)), vec![0]);
    assert!(drain(&mut f.tab).is_empty(), "posted once");
    f.tab.poll();
    f.tab.checkpoint();
    let after = f.kv.get(WORKSPACES_TREE, key.as_bytes()).unwrap().unwrap();
    assert_eq!(before, after, "the project's workspace is untouched");
}

/// `:q` on a dirty edit-set file refuses as always; `:cq` closes
/// everything unsaved and ends with 1, and the discarded text is not kept
/// for the next open; outside an edit session `:cq` ends nothing.
#[test]
fn cq_ends_with_one_and_q_refuses_a_dirty_file() {
    let mut f = fixture("cq", Config::default());
    let (_, in_repo, _) = layout(&f.dir);
    feed(&mut f.tab, ":cq\n");
    assert!(
        f.tab
            .status
            .as_ref()
            .is_some_and(|(m, _)| m.contains(":cq ends an edit session"))
    );
    assert!(end_codes(&drain(&mut f.tab)).is_empty());

    f.tab.set_edit_session(true);
    f.tab.open_path(&in_repo);
    f.tab.set_edit_set(vec![in_repo.clone()]);
    feed(&mut f.tab, "Atyped");
    esc(&mut f.tab);
    feed(&mut f.tab, ":q\n");
    assert!(end_codes(&drain(&mut f.tab)).is_empty(), "dirty: refused");
    assert_eq!(f.tab.buffers.len(), 1);
    feed(&mut f.tab, ":close\n");
    assert!(
        f.tab.layout.is_some(),
        ":close on the last pane with unsaved edits is refused"
    );
    assert!(end_codes(&drain(&mut f.tab)).is_empty());
    feed(&mut f.tab, ":cq\n");
    assert_eq!(end_codes(&drain(&mut f.tab)), vec![1]);
    assert!(f.tab.buffers.is_empty());
    assert_eq!(
        fs::read_to_string(&in_repo).unwrap(),
        "one\n",
        "nothing saved"
    );
    let shared = f.tab.docs.lock().unwrap().snapshot(&in_repo);
    assert!(
        shared.is_none_or(|e| !e.dirty),
        "the discarded text is gone from the store"
    );
}

/// `:q!` on the last file ends with 0 (the file as it was on disk);
/// `:close` on a clean last pane ends too.
#[test]
fn force_quit_and_close_end_the_session() {
    let mut f = fixture("qbang", Config::default());
    let (_, in_repo, plain) = layout(&f.dir);
    f.tab.set_edit_session(true);
    f.tab.open_path(&in_repo);
    f.tab.set_edit_set(vec![in_repo.clone()]);
    feed(&mut f.tab, "Ax");
    esc(&mut f.tab);
    feed(&mut f.tab, ":q!\n");
    assert_eq!(end_codes(&drain(&mut f.tab)), vec![0]);

    let mut g = fixture("close", Config::default());
    g.tab.set_edit_session(true);
    g.tab.open_path(&plain);
    g.tab.set_edit_set(vec![plain.clone()]);
    feed(&mut g.tab, ":close\n");
    assert_eq!(end_codes(&drain(&mut g.tab)), vec![0]);
}

/// The owner's everyday flow: `kl e` in a git repo (a fresh tab, no root,
/// the session's cwd the repo), `<leader> e`, `l` on a file. The sidebar
/// opens it through `open_or_focus`, which adopts the root: exactly one
/// `IndexProject` for the repo, and nothing more on the next polls / keys.
#[test]
fn a_file_opened_from_the_explorer_sidebar_queues_its_repo() {
    let mut f = fixture("sidebar", Config::default());
    let (repo, _, _) = layout(&f.dir);
    let root = fs::canonicalize(&repo).unwrap();
    let top = root.join("top.txt");
    fs::write(&top, "top\n").unwrap();
    f.tab.ctx = SessionCtx::new(root.clone(), "sh".into());
    assert!(f.tab.current_project_root.is_none());
    let leader = f.tab.leader_char;
    feed(&mut f.tab, &format!("{leader}e"));
    assert!(f.tab.explorer_focused, "the sidebar has the keys");
    let row = {
        let ex = f.tab.explorer.as_mut().unwrap();
        let row = ex.entries.iter().position(|e| e.path == top).unwrap();
        ex.cursor = row;
        row
    };
    assert!(row > 0, "the file is below `src`");
    feed(&mut f.tab, "l");
    assert_eq!(f.tab.buffers.len(), 1, "the file opened");
    assert_eq!(f.tab.current_project_root.as_deref(), Some(root.as_path()));
    assert_eq!(index_roots(&drain(&mut f.tab)), vec![root]);
    f.tab.poll();
    feed(&mut f.tab, "jk");
    assert!(drain(&mut f.tab).is_empty(), "queued once");
}

/// The first file of a session with no root yet (`:e`, through
/// `open_or_focus`) adopts its root and queues the project once; a second
/// file in it queues nothing.
#[test]
fn the_first_file_with_no_root_queues_its_project() {
    let mut f = fixture("first-e", Config::default());
    let (repo, in_repo, _) = layout(&f.dir);
    feed(&mut f.tab, &format!(":e {}\n", in_repo.display()));
    assert_eq!(f.tab.buffers.len(), 1);
    assert_eq!(
        index_roots(&drain(&mut f.tab)),
        vec![fs::canonicalize(&repo).unwrap()]
    );
    let other = repo.join("src/c.txt");
    fs::write(&other, "c\n").unwrap();
    feed(&mut f.tab, &format!(":e {}\n", other.display()));
    assert!(index_roots(&drain(&mut f.tab)).is_empty(), "the same root");
}

/// A first file in a folder with no marker (the fallback root) queues
/// nothing, by `:e` as by the sidebar.
#[test]
fn a_first_file_under_a_fallback_root_queues_nothing() {
    let mut f = fixture("first-plain", Config::default());
    let (_, _, plain) = layout(&f.dir);
    feed(&mut f.tab, &format!(":e {}\n", plain.display()));
    assert_eq!(f.tab.buffers.len(), 1);
    assert!(f.tab.current_project_root.is_some(), "the root is adopted");
    assert!(index_roots(&drain(&mut f.tab)).is_empty());
}

/// `:wload` (and the picker, which loads the same way) of a project's
/// workspace queues its root once per root change: loading it again, and
/// every poll and key after, queues nothing more; loading it after
/// another root queues it again (the shell's index dedupes the run).
#[test]
fn a_workspace_load_queues_its_root_once_per_change() {
    let mut f = fixture("wload", Config::default());
    let (repo, in_repo, plain) = layout(&f.dir);
    let root = fs::canonicalize(&repo).unwrap();
    f.tab.open_path(&in_repo);
    feed(&mut f.tab, ":wsave proj\n");
    drain(&mut f.tab);
    f.tab.open_path(&plain);
    assert!(
        index_roots(&drain(&mut f.tab)).is_empty(),
        "a fallback root"
    );

    feed(&mut f.tab, ":wload proj\n");
    assert_eq!(f.tab.current_project_root.as_deref(), Some(root.as_path()));
    assert_eq!(index_roots(&drain(&mut f.tab)), vec![root.clone()]);
    feed(&mut f.tab, ":wload proj\n");
    f.tab.poll();
    feed(&mut f.tab, "jk");
    assert!(
        index_roots(&drain(&mut f.tab)).is_empty(),
        "the same root again: nothing"
    );

    f.tab.open_path(&plain);
    drain(&mut f.tab);
    f.tab.workspace_load("proj");
    assert_eq!(
        index_roots(&drain(&mut f.tab)),
        vec![root],
        "back to it after another root"
    );
}

/// Session restore (`restore_project`) queues the root, whether or not a
/// workspace was saved for it; a restored fallback root or a folder that
/// is gone queues nothing.
#[test]
fn restore_project_queues_a_project_only() {
    let mut f = fixture("restore", Config::default());
    let (repo, _, _) = layout(&f.dir);
    let root = fs::canonicalize(&repo).unwrap();
    f.tab.restore_project(root.clone());
    assert_eq!(index_roots(&drain(&mut f.tab)), vec![root.clone()]);

    let mut g = fixture("restore-plain", Config::default());
    layout(&g.dir);
    g.tab
        .restore_project(fs::canonicalize(g.dir.join("plain")).unwrap());
    assert!(
        index_roots(&drain(&mut g.tab)).is_empty(),
        "a fallback root"
    );
    g.tab.restore_project(root.join("gone"));
    assert!(
        index_roots(&drain(&mut g.tab)).is_empty(),
        "a folder that is gone (inside a repo) is not its repo"
    );
}

/// With `[coder] auto_index = false` no path queues anything; in an edit
/// session neither.
#[test]
fn no_path_queues_with_auto_index_off_or_in_an_edit_session() {
    let mut config = Config::default();
    config.coder.auto_index = false;
    let mut f = fixture("paths-off", config);
    let (repo, in_repo, _) = layout(&f.dir);
    let root = fs::canonicalize(&repo).unwrap();
    feed(&mut f.tab, &format!(":e {}\n", in_repo.display()));
    feed(&mut f.tab, ":wsave proj\n");
    f.tab.restore_project(root.clone());
    f.tab.workspace_load("proj");
    assert!(index_roots(&drain(&mut f.tab)).is_empty(), "auto_index off");

    let mut g = fixture("paths-edit", Config::default());
    g.tab.set_edit_session(true);
    g.tab.restore_project(root);
    feed(&mut g.tab, &format!(":e {}\n", in_repo.display()));
    assert!(
        index_roots(&drain(&mut g.tab)).is_empty(),
        "an edit session"
    );
}
