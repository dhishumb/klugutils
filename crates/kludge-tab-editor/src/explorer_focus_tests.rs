//! The explorer sidebar after the last buffer / pane closes (the 5.7.0
//! report: "the control goes away"): with no buffer open, an open
//! explorer has the keys.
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
    let dir = std::env::temp_dir().join(format!("kludge-ed-exfocus-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    for f in ["a.txt", "b.txt", "c.txt"] {
        fs::write(dir.join(f), format!("{f}\n")).unwrap();
    }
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

fn cursor(tab: &EditorTab) -> usize {
    tab.explorer.as_ref().map_or(usize::MAX, |e| e.cursor)
}

/// `<leader> e`, then `l` on `a.txt` (the first row): the file opens and
/// the keys go to its pane, as today.
fn open_from_the_explorer(f: &mut Fx) {
    leader(&mut f.tab, "e");
    assert!(f.tab.explorer.is_some() && f.tab.explorer_focused);
    feed(&mut f.tab, "l");
    assert_eq!(f.tab.buffers.len(), 1);
    assert!(f.tab.layout.is_some() && !f.tab.explorer_focused);
}

/// Every way the last buffer / pane goes (`:q`, `:bd`, their `!` forms,
/// `:wq`, `:close`) hands the open explorer the keys: the tab captures
/// input, `j` / `k` move the tree's cursor, the Here title says explorer.
#[test]
fn each_close_path_focuses_the_explorer() {
    for close in [":q\n", ":bd\n", ":q!\n", ":bd!\n", ":wq\n", ":close\n"] {
        let mut f = fixture("close");
        open_from_the_explorer(&mut f);
        feed(&mut f.tab, close);
        assert!(f.tab.layout.is_none(), "{close:?}");
        assert!(
            f.tab.explorer_focused,
            "{close:?}: the explorer has the keys"
        );
        assert!(f.tab.captures_input(), "{close:?}");
        assert_eq!(cursor(&f.tab), 0);
        feed(&mut f.tab, "j");
        assert_eq!(cursor(&f.tab), 1, "{close:?}: j moves the cursor");
        feed(&mut f.tab, "jk");
        assert_eq!(cursor(&f.tab), 1, "{close:?}: k moves it back");
        let here = f.tab.help_here();
        assert!(here.title.contains("explorer"), "{close:?}: {}", here.title);
    }
}

/// With no buffer open: `Esc` and `<leader> l` keep the explorer's keys
/// (nothing else could take them), `<leader> h` focuses it (and stays
/// put when it already has them), `Enter` on a file opens it and the
/// keys go to its pane as before.
#[test]
fn enter_opens_a_file_and_esc_keeps_the_keys() {
    let mut f = fixture("enter");
    open_from_the_explorer(&mut f);
    feed(&mut f.tab, ":q\n");
    feed(&mut f.tab, "\x1b");
    assert!(f.tab.explorer_focused, "Esc keeps the keys");
    leader(&mut f.tab, "l");
    assert!(f.tab.explorer_focused, "<leader> l keeps the keys");
    let root = f.tab.explorer.as_ref().map(|e| e.root.clone());
    leader(&mut f.tab, "h");
    assert!(f.tab.explorer_focused);
    assert_eq!(
        f.tab.explorer.as_ref().map(|e| e.root.clone()),
        root,
        "<leader> h does not go up a directory"
    );
    // A state that left it unfocused: `<leader> h` gives it the keys.
    f.tab.explorer_focused = false;
    assert!(f.tab.handle_leader_key(KeyCode::Char('h')));
    assert!(f.tab.explorer_focused);

    // `j` to b.txt, Enter opens it.
    feed(&mut f.tab, "j\n");
    assert_eq!(f.tab.buffers.len(), 1);
    assert!(f.tab.buffers[0].path.ends_with("b.txt"));
    assert!(f.tab.layout.is_some() && !f.tab.explorer_focused);
    assert!(f.tab.explorer.is_some(), "the explorer stays open");
    // With a buffer, Esc in the explorer goes back to the pane as before.
    leader(&mut f.tab, "h");
    assert!(f.tab.explorer_focused);
    feed(&mut f.tab, "\x1b");
    assert!(!f.tab.explorer_focused);
}

/// `<leader> e` with no buffer open closes the explorer, as before; the
/// Here section is the empty state's then.
#[test]
fn leader_e_closes_the_explorer() {
    let mut f = fixture("close-ex");
    open_from_the_explorer(&mut f);
    feed(&mut f.tab, ":close\n");
    assert!(f.tab.explorer_focused);
    leader(&mut f.tab, "e");
    assert!(f.tab.explorer.is_none() && !f.tab.explorer_focused);
    assert!(!f.tab.captures_input());
    assert_eq!(f.tab.help_here().title, "Here: no buffer open");
    // And again: open, focused.
    leader(&mut f.tab, "e");
    assert!(f.tab.explorer.is_some() && f.tab.explorer_focused);
}

/// The last buffer closed while the keys are in its pane and the
/// explorer is closed: the empty state, as before.
#[test]
fn no_explorer_no_focus() {
    let mut f = fixture("none");
    open_from_the_explorer(&mut f);
    leader(&mut f.tab, "e");
    assert!(f.tab.explorer.is_none());
    feed(&mut f.tab, ":q\n");
    assert!(f.tab.layout.is_none() && !f.tab.explorer_focused);
    assert!(!f.tab.captures_input());
}
