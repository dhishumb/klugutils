//! The explorer's root (8.20.1, the user's report: "i open a file that is
//! nested down and then open explorer, the default view is just the
//! folder for the file and not the project root"). One rule for every
//! tree the editor makes - `explorer_root_rule` - and the active file
//! revealed in it.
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

/// `<dir>/proj` (a `.git` marker) holding `a/b/c/deep.txt`, `a/side.txt`,
/// `z/other.txt`, `top.txt`; `<dir>/loose/x/y.txt` in no project; the
/// session's directory is `<dir>/<cwd>`.
fn fixture(name: &str, cwd: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-exroot-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let p = dir.join("proj");
    fs::create_dir_all(p.join(".git")).unwrap();
    fs::create_dir_all(p.join("a/b/c")).unwrap();
    fs::create_dir_all(p.join("z")).unwrap();
    fs::create_dir_all(dir.join("loose/x")).unwrap();
    fs::create_dir_all(dir.join("elsewhere")).unwrap();
    for f in ["a/b/c/deep.txt", "a/side.txt", "z/other.txt", "top.txt"] {
        fs::write(p.join(f), "x\n").unwrap();
    }
    fs::write(dir.join("loose/x/y.txt"), "y\n").unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        None,
        SessionCtx::new(dir.join(cwd), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = kludge_buffer::registers::Registers::in_memory();
    Fx { tab, dir, _rt: rt }
}

fn key(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn feed(tab: &mut EditorTab, s: &str) {
    for c in s.chars() {
        match c {
            '\n' => key(tab, KeyCode::Enter),
            '\x1b' => key(tab, KeyCode::Esc),
            c => key(tab, KeyCode::Char(c)),
        }
    }
}

fn leader(tab: &mut EditorTab, then: &str) {
    let l = tab.leader_char;
    key(tab, KeyCode::Char(l));
    feed(tab, then);
}

fn ex(tab: &EditorTab) -> &Explorer {
    tab.explorer.as_ref().expect("the explorer is open")
}

/// The row under the cursor, relative to the tree's root.
fn at_cursor(tab: &EditorTab) -> PathBuf {
    let e = ex(tab);
    e.entries[e.cursor]
        .path
        .strip_prefix(&e.root)
        .unwrap()
        .to_path_buf()
}

/// The top-level names of the tree.
fn top_level(tab: &EditorTab) -> Vec<String> {
    ex(tab)
        .entries
        .iter()
        .filter(|e| e.depth == 0)
        .map(|e| e.name.clone())
        .collect()
}

fn open_dirs(tab: &EditorTab) -> Vec<PathBuf> {
    let e = ex(tab);
    e.entries
        .iter()
        .filter(|r| r.is_open)
        .map(|r| r.path.strip_prefix(&e.root).unwrap().to_path_buf())
        .collect()
}

/// The report: `kl` in the project, a file three folders down, `<leader>
/// e` - the project's tree, the path to the file open, the cursor on it.
#[test]
fn leader_e_roots_at_the_project_and_reveals_the_file() {
    let mut f = fixture("nested", "proj");
    let file = f.dir.join("proj/a/b/c/deep.txt");
    feed(&mut f.tab, &format!(":e {}\n", file.display()));
    leader(&mut f.tab, "e");
    assert_eq!(ex(&f.tab).root, f.dir.join("proj"));
    assert_eq!(top_level(&f.tab), ["a", "z", "top.txt"]);
    assert_eq!(at_cursor(&f.tab), Path::new("a/b/c/deep.txt"));
    assert!(f.tab.explorer_focused);
    // Only the path to the file is read: `z` stays closed.
    assert_eq!(
        open_dirs(&f.tab),
        [Path::new("a"), Path::new("a/b"), Path::new("a/b/c")]
    );
}

/// Started in a folder of the project holding the file: that folder is
/// the root (the directory `kl` was started in).
#[test]
fn started_in_a_subfolder_roots_there() {
    let mut f = fixture("subdir", "proj/a");
    let file = f.dir.join("proj/a/b/c/deep.txt");
    feed(&mut f.tab, &format!(":e {}\n", file.display()));
    leader(&mut f.tab, "e");
    assert_eq!(ex(&f.tab).root, f.dir.join("proj/a"));
    assert_eq!(at_cursor(&f.tab), Path::new("b/c/deep.txt"));
}

/// Started outside the project (another folder, or above it): the
/// file's project by its marker.
#[test]
fn started_elsewhere_roots_at_the_files_project() {
    for cwd in ["elsewhere", ""] {
        let mut f = fixture("elsewhere", cwd);
        let file = f.dir.join("proj/a/b/c/deep.txt");
        feed(&mut f.tab, &format!(":e {}\n", file.display()));
        leader(&mut f.tab, "e");
        assert_eq!(ex(&f.tab).root, f.dir.join("proj"), "started in {cwd:?}");
        assert_eq!(at_cursor(&f.tab), Path::new("a/b/c/deep.txt"));
    }
}

/// A file in no project, the session elsewhere: the file's folder, as
/// before.
#[test]
fn a_file_outside_any_project_roots_at_its_folder() {
    let mut f = fixture("loose", "elsewhere");
    let file = f.dir.join("loose/x/y.txt");
    feed(&mut f.tab, &format!(":e {}\n", file.display()));
    leader(&mut f.tab, "e");
    assert_eq!(ex(&f.tab).root, f.dir.join("loose/x"));
    assert_eq!(at_cursor(&f.tab), Path::new("y.txt"));
}

/// No buffer open: the session's directory, as before.
#[test]
fn no_buffer_roots_at_the_session_directory() {
    let mut f = fixture("nobuf", "proj/a");
    leader(&mut f.tab, "e");
    assert_eq!(ex(&f.tab).root, f.dir.join("proj/a"));
    assert_eq!(f.tab.explorer_root_for(None), f.dir.join("proj/a"));
}

/// `h` from the revealed file climbs the tree: to its folder's row, then
/// closing each folder, up to the top level, where it stops.
#[test]
fn h_climbs_from_the_revealed_file_to_the_top() {
    let mut f = fixture("climb", "proj");
    let file = f.dir.join("proj/a/b/c/deep.txt");
    feed(&mut f.tab, &format!(":e {}\n", file.display()));
    leader(&mut f.tab, "e");
    feed(&mut f.tab, "h");
    assert_eq!(at_cursor(&f.tab), Path::new("a/b/c"));
    feed(&mut f.tab, "h"); // closes c
    assert_eq!(open_dirs(&f.tab), [Path::new("a"), Path::new("a/b")]);
    feed(&mut f.tab, "hhhh");
    assert_eq!(at_cursor(&f.tab), Path::new("a"));
    assert!(open_dirs(&f.tab).is_empty());
    feed(&mut f.tab, "h");
    assert_eq!(at_cursor(&f.tab), Path::new("a"));
}

/// A file opened through `open_path` (the Files tab, a picker, another
/// tab's route) while a tree on another root shows: the tree moves to
/// the rule's root, the file revealed. A tree already there is left as
/// the user has it.
#[test]
fn opening_a_file_retargets_an_open_tree_by_the_same_rule() {
    let mut f = fixture("retarget", "elsewhere");
    let p = f.dir.join("proj");
    f.tab.open_path(&p.join("top.txt"));
    feed(&mut f.tab, &format!(":Lex {}\n", p.join("z").display()));
    assert_eq!(ex(&f.tab).root, p.join("z"));
    key(&mut f.tab, KeyCode::Esc);
    f.tab.open_path(&p.join("a/b/c/deep.txt"));
    assert_eq!(ex(&f.tab).root, p);
    assert_eq!(at_cursor(&f.tab), Path::new("a/b/c/deep.txt"));
    // `z` opened by hand, then a file in the same project: kept.
    let z = ex(&f.tab)
        .entries
        .iter()
        .position(|e| e.name == "z")
        .unwrap();
    let e = f.tab.explorer.as_mut().unwrap();
    e.cursor = z;
    e.activate();
    f.tab.open_path(&p.join("top.txt"));
    assert!(open_dirs(&f.tab).contains(&PathBuf::from("z")));
}

/// A workspace saved with the tree on a file's folder (as before 8.20.1)
/// restores on the project, the file revealed; a saved root wider than
/// the project stays.
#[test]
fn a_restored_tree_follows_the_rule() {
    let mut f = fixture("restore", "elsewhere");
    let file = f.dir.join("proj/a/b/c/deep.txt");
    feed(&mut f.tab, &format!(":e {}\n", file.display()));
    f.tab.explorer = Some(Explorer::new(f.dir.join("proj/a/b/c")));
    f.tab.workspace_save("ws");
    f.tab.explorer = None;
    f.tab.workspace_load("ws");
    assert_eq!(ex(&f.tab).root, f.dir.join("proj"));
    assert_eq!(at_cursor(&f.tab), Path::new("a/b/c/deep.txt"));

    f.tab.explorer = Some(Explorer::new(f.dir.clone()));
    f.tab.workspace_save("wide");
    f.tab.explorer = None;
    f.tab.workspace_load("wide");
    assert_eq!(ex(&f.tab).root, f.dir);
    assert_eq!(at_cursor(&f.tab), Path::new("proj/a/b/c/deep.txt"));
}

/// A hidden folder on the path while hidden files are off: the cursor on
/// the deepest row shown (the tree is not changed to show it).
#[test]
fn a_hidden_path_reveals_as_far_as_it_shows() {
    let f = fixture("hidden", "proj");
    let p = f.dir.join("proj");
    fs::create_dir_all(p.join("a/.cfg")).unwrap();
    fs::write(p.join("a/.cfg/h.txt"), "h\n").unwrap();
    let mut e = Explorer::new(p.clone());
    assert!(!e.reveal(&p.join("a/.cfg/h.txt")));
    assert_eq!(e.entries[e.cursor].path, p.join("a"));
    e.toggle_hidden();
    assert!(e.reveal(&p.join("a/.cfg/h.txt")));
    assert_eq!(e.entries[e.cursor].path, p.join("a/.cfg/h.txt"));
}

/// The rule itself: a debug set's app root wins for its files; the
/// session's directory never roots a project's file at `/`.
#[test]
fn the_rule_prefers_the_set_root_and_refuses_the_filesystem_root() {
    let f = fixture("rule", "proj");
    let p = f.dir.join("proj");
    let file = p.join("a/b/c/deep.txt");
    assert_eq!(
        explorer_root_rule(&file, Some(&p.join("a")), &f.dir),
        p.join("a")
    );
    // A set root not holding the file is passed over.
    assert_eq!(explorer_root_rule(&file, Some(&p.join("z")), &f.dir), p);
    assert_eq!(
        explorer_root_rule(&f.dir.join("loose/x/y.txt"), None, Path::new("/")),
        f.dir.join("loose/x")
    );
}
