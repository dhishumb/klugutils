//! Editor pass 2 at the tab level: git signs / hunks / stage / reset /
//! blame against a fixture repo (skipped without `git`), inlay hints and
//! diagnostic text from a fake server (skipped without `python3`), the
//! diagnostics float, the buffer picker and recent files, file tree
//! edits, the large-file guard, auto comments with a fake agent, sending
//! a selection, increments, and the `?` modal listing every new key.
use super::*;
use kludge_lsp::ServerSpec;
use kludge_storage::StorageResult;
use ratatui::{Terminal, backend::TestBackend};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

#[derive(Default)]
struct MemKv(Mutex<Rows>);

impl KvStore for MemKv {
    fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&(t.to_string(), k.to_vec()))
            .cloned())
    }
    fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
        self.0
            .lock()
            .unwrap()
            .insert((t.to_string(), k.to_vec()), v.to_vec());
        Ok(())
    }
    fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
        self.0.lock().unwrap().remove(&(t.to_string(), k.to_vec()));
        Ok(())
    }
    fn iter(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|((tt, _), _)| tt == t)
            .skip(skip)
            .take(limit)
            .map(|((_, k), v)| (k.clone(), v.clone()))
            .collect())
    }
    fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        Ok(self
            .iter(t, skip, limit)?
            .into_iter()
            .map(|(k, _)| k)
            .collect())
    }
    fn len(&self, t: &str) -> StorageResult<usize> {
        Ok(self.iter(t, 0, usize::MAX)?.len())
    }
    fn clear(&self, t: &str) -> StorageResult<()> {
        self.0.lock().unwrap().retain(|(tt, _), _| tt != t);
        Ok(())
    }
    fn tables(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }
    fn flush(&self) -> StorageResult<()> {
        Ok(())
    }
}

/// A server with inlay hints (`: i32` on line 0) and one diagnostic per
/// line 0 / line 1 on open, incremental sync.
const HINTS: &str = r#"
import sys, json
inp, out = sys.stdin.buffer, sys.stdout.buffer
def send(msg):
    b = json.dumps(msg).encode()
    out.write(b'Content-Length: %d\r\n\r\n' % len(b) + b)
    out.flush()
def rng(l, a, b):
    return {'start': {'line': l, 'character': a}, 'end': {'line': l, 'character': b}}
while True:
    headers = {}
    while True:
        line = inp.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b':', 1)
        headers[k.strip().lower()] = v.strip()
    body = json.loads(inp.read(int(headers[b'content-length'])))
    m = body.get('method')
    p = body.get('params') or {}
    uri = (p.get('textDocument') or {}).get('uri', '')
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'capabilities': {
            'textDocumentSync': 2, 'inlayHintProvider': True}}})
    elif m == 'textDocument/didOpen':
        send({'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {'uri': uri, 'diagnostics': [
            {'range': rng(0, 4, 5), 'message': 'unused variable `x`', 'severity': 2, 'source': 'fake'},
            {'range': rng(0, 8, 9), 'message': 'second note\nwith a detail line', 'severity': 3}]}})
    elif m == 'textDocument/inlayHint':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [
            {'position': {'line': 0, 'character': 5}, 'label': ': i32', 'kind': 1}]})
    elif m == 'exit':
        sys.exit(0)
    elif 'id' in body:
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
"#;

fn have(prog: &str, arg: &str) -> bool {
    std::process::Command::new(prog)
        .arg(arg)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

struct Fx {
    tab: EditorTab,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kludge-ed-p2-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(dir).unwrap()
}

fn fixture_with(name: &str, server: Option<&'static str>, config: Config) -> Fx {
    let dir = scratch_dir(name);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut lsp = LspManager::new(rt.handle().clone());
    if let Some(script) = server {
        lsp.set_spec_override(Some(ServerSpec {
            language_id: "fake",
            program: "python3",
            args: Box::leak(Box::new(["-c", script])),
            root_markers: &[],
        }));
    }
    let kv = Arc::new(MemKv::default());
    let mut tab = EditorTab::new(
        Arc::new(lsp),
        Arc::new(config),
        kv,
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = Registers::in_memory();
    tab.use_trash = false;
    Fx { tab, dir, _rt: rt }
}

fn fixture(name: &str, server: Option<&'static str>) -> Fx {
    fixture_with(name, server, Config::default())
}

fn key(tab: &mut EditorTab, code: KeyCode) {
    let m = match code {
        KeyCode::Char(c) if c.is_uppercase() => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    tab.handle_event(&Event::Key(KeyEvent::new(code, m)));
}

fn keys(tab: &mut EditorTab, s: &str) {
    for c in s.chars() {
        key(tab, KeyCode::Char(c));
    }
}

fn ex(tab: &mut EditorTab, cmd: &str) {
    keys(tab, cmd);
    key(tab, KeyCode::Enter);
}

fn draw(tab: &mut EditorTab) -> ratatui::buffer::Buffer {
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|f| tab.render(f, f.area())).unwrap();
    term.backend().buffer().clone()
}

fn screen(buf: &ratatui::buffer::Buffer) -> Vec<String> {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

/// Poll (and draw: diagnostics drain on the render path) until `done`;
/// 60 s is a hang-catcher only.
fn settle(tab: &mut EditorTab, done: impl Fn(&mut EditorTab) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(60);
    while Instant::now() < until {
        tab.poll();
        draw(tab);
        if done(tab) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn active_text(tab: &EditorTab) -> String {
    tab.active_buffer().map(Buffer::text).unwrap_or_default()
}

fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo(name: &str) -> Option<Fx> {
    if !have("git", "--version") {
        eprintln!("skipped: no git");
        return None;
    }
    let f = fixture(name, None);
    git(&f.dir, &["init", "-q"]);
    git(&f.dir, &["config", "user.name", "Ada Tester"]);
    git(&f.dir, &["config", "user.email", "ada@example.com"]);
    git(&f.dir, &["config", "commit.gpgsign", "false"]);
    fs::write(f.dir.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    git(&f.dir, &["add", "a.txt"]);
    git(&f.dir, &["commit", "-q", "-m", "first commit"]);
    Some(f)
}

// ---- 1. git ------------------------------------------------------------------

#[test]
fn git_signs_hunks_stage_reset_and_blame() {
    let Some(mut f) = repo("git") else { return };
    let a = f.dir.join("a.txt");
    // Changed `two`, added after `three`, deleted `five` - on disk, and
    // committed, so the index has the old text.
    fs::write(&a, "one\nTWO\nthree\nnew\nfour\n").unwrap();
    f.tab.open_path(&a);
    let path = a.clone();
    assert!(
        settle(&mut f.tab, |t| t
            .git_signs_for(&path)
            .is_some_and(|s| s.len() == 3)),
        "signs: {:?}",
        f.tab.git_signs_for(&a)
    );
    let signs = f.tab.git_signs_for(&a).unwrap().clone();
    assert_eq!(signs.get(&1), Some(&gutter_git::Sign::Changed));
    assert_eq!(signs.get(&3), Some(&gutter_git::Sign::Added));
    assert_eq!(signs.get(&4), Some(&gutter_git::Sign::Deleted));
    // The diff ran on the git worker, not this (the session's) thread.
    let here = std::thread::current().name().unwrap_or("").to_string();
    assert_eq!(f.tab.last_git_thread(), Some("kludge-editor-git"));
    assert_ne!(f.tab.last_git_thread(), Some(here.as_str()));
    // The gutter draws them, ASCII.
    let rows = screen(&draw(&mut f.tab));
    assert!(
        rows.iter().any(|r| r.starts_with("~") && r.contains("TWO")),
        "{rows:#?}"
    );
    assert!(rows.iter().any(|r| r.starts_with("+") && r.contains("new")));
    assert!(
        rows.iter()
            .any(|r| r.starts_with("_") && r.contains("four"))
    );

    // ]c / [c.
    keys(&mut f.tab, "]c");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(1));
    keys(&mut f.tab, "]c");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(3));
    keys(&mut f.tab, "[c");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(1));

    // Preview: the unified text in the read-only popup.
    keys(&mut f.tab, " gp");
    let p = f.tab.popup.as_ref().expect("preview popup");
    assert_eq!(p.buf.text(), "@@ -2,1 +2,1 @@\n-two\n+TWO\n");
    key(&mut f.tab, KeyCode::Esc);
    assert!(f.tab.popup.is_none());

    // Stage the changed hunk: the index gets `TWO`, the sign goes.
    keys(&mut f.tab, " gs");
    assert!(
        settle(&mut f.tab, |t| git(&t.dir_for_tests(), &["show", ":a.txt"])
            .contains("TWO")
            && t.git_signs_for(&path).is_some_and(|s| s.len() == 2)),
        "{} / {:?}",
        status(&f.tab),
        f.tab.git_signs_for(&a)
    );
    assert!(git(&f.dir, &["show", ":a.txt"]).starts_with("one\nTWO\nthree\nfour\nfive"));

    // Reset the added hunk (asks first), then :w puts it on disk.
    keys(&mut f.tab, "]c");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(3));
    keys(&mut f.tab, " gr");
    assert!(status(&f.tab).contains("y / n"));
    key(&mut f.tab, KeyCode::Char('y'));
    assert_eq!(active_text(&f.tab), "one\nTWO\nthree\nfour\n");
    keys(&mut f.tab, "u");
    assert_eq!(
        active_text(&f.tab),
        "one\nTWO\nthree\nnew\nfour\n",
        "one undo step"
    );
    keys(&mut f.tab, "U");
    ex(&mut f.tab, ":w");
    assert_eq!(fs::read_to_string(&a).unwrap(), "one\nTWO\nthree\nfour\n");

    // Blame: line 1 is committed; a buffer-only line is not.
    keys(&mut f.tab, "gg");
    keys(&mut f.tab, " gb");
    assert!(
        settle(&mut f.tab, |t| status(t).starts_with("Ada Tester  ")),
        "{}",
        status(&f.tab)
    );
    let s = status(&f.tab);
    assert!(s.contains("  first commit  "), "{s}");
    assert_eq!(
        s.split("  ").last().map(str::len),
        Some(8),
        "an 8-char sha: {s}"
    );
    // `<leader> g l`: the blame as text after the cursor line.
    keys(&mut f.tab, " gl");
    assert!(
        settle(&mut f.tab, |t| screen(&draw(t))
            .iter()
            .any(|r| r.contains("one  Ada Tester"))),
        "{:#?}",
        screen(&draw(&mut f.tab))
    );
    let _ = fs::remove_dir_all(&f.dir);
}

impl EditorTab {
    fn dir_for_tests(&self) -> PathBuf {
        self.ctx.cwd_buf()
    }
}

#[test]
fn no_git_means_no_signs_and_no_error() {
    let mut f = fixture("norepo", None);
    let a = f.dir.join("plain.txt");
    fs::write(&a, "x\ny\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, "Az");
    key(&mut f.tab, KeyCode::Esc);
    // The worker answers "not a repo" (no signs); poll until it has.
    let path = a.clone();
    let got = settle(&mut f.tab, |t| {
        t.git
            .files
            .get(&path)
            .is_some_and(|f| f.asked_rev.is_some())
            && t.last_git_thread().is_some()
    });
    assert!(got);
    assert!(f.tab.git_signs_for(&a).is_none_or(|s| s.is_empty()));
    assert!(
        !status(&f.tab).contains("git"),
        "no error: {}",
        status(&f.tab)
    );
    keys(&mut f.tab, " gs");
    assert_eq!(status(&f.tab), "no hunk under the cursor");
    let _ = fs::remove_dir_all(&f.dir);
}

/// The memory rule: a file's git state lives while a buffer shows it.
/// Open three, close two: the next index check leaves one entry, and a
/// late diff for a closed file does not bring its entry back.
#[test]
fn closed_buffers_leave_no_git_state() {
    let mut f = fixture("gitprune", None);
    let paths: Vec<PathBuf> = (0..3).map(|i| f.dir.join(format!("f{i}.txt"))).collect();
    for p in &paths {
        fs::write(p, "x\n").unwrap();
        f.tab.open_path(p);
    }
    let all = paths.clone();
    assert!(settle(&mut f.tab, |t| all.iter().all(|p| t
        .git
        .files
        .get(p)
        .is_some_and(|g| g.asked_rev.is_some()))));
    // A diff for f0 asked again, then f0 and f1 closed before it lands.
    let i0 = f
        .tab
        .buffers
        .iter()
        .position(|b| b.path == paths[0])
        .unwrap();
    f.tab.git_refresh(i0);
    ex(&mut f.tab, ":bd");
    ex(&mut f.tab, ":bd");
    let left: Vec<PathBuf> = f.tab.buffers.iter().map(|b| b.path.clone()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
    f.tab.git.last_index_check = None;
    f.tab.poll();
    assert_eq!(
        f.tab.git.files.keys().cloned().collect::<Vec<_>>(),
        left,
        "only the open buffer's entry"
    );
    // The late answers land on nothing.
    assert!(settle(&mut f.tab, |t| t.git.worker.idle()));
    assert_eq!(f.tab.git.files.len(), 1);
    assert!(f.tab.git.index_seen.len() <= 1);
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 3 + 4. inlay hints, diagnostic text, the float ---------------------------

#[test]
fn inlay_hints_and_diagnostic_text_from_a_server() {
    if !have("python3", "-V") {
        eprintln!("skipped: no python3");
        return;
    }
    let mut f = fixture("hints", Some(HINTS));
    let a = f.dir.join("a.fake");
    fs::write(&a, "let x = 1;\nlet y = 2;\n").unwrap();
    f.tab.open_path(&a);
    let row_of = |rows: &[String], needle: &str| rows.iter().find(|r| r.contains(needle)).cloned();
    assert!(
        settle(&mut f.tab, |t| {
            let rows = screen(&draw(t));
            row_of(&rows, "let x = 1;").is_some_and(|r| r.contains(": i32"))
        }),
        "{:#?}",
        screen(&draw(&mut f.tab))
    );
    let rows = screen(&draw(&mut f.tab));
    let r0 = row_of(&rows, "let x = 1;").unwrap();
    // After the text, never inside it: the hint, then the diagnostic.
    assert!(
        r0.contains("let x = 1;  : i32  unused variable `x`"),
        "{r0}"
    );
    // The cursor cell is where it was without hints.
    let with = f
        .tab
        .active_buffer()
        .unwrap()
        .editor
        .cursor_screen_position();
    keys(&mut f.tab, " rh");
    assert_eq!(status(&f.tab), "inlay hints: off");
    let rows = screen(&draw(&mut f.tab));
    assert!(!row_of(&rows, "let x = 1;").unwrap().contains(": i32"));
    assert_eq!(
        f.tab
            .active_buffer()
            .unwrap()
            .editor
            .cursor_screen_position(),
        with
    );
    keys(&mut f.tab, " rv");
    assert_eq!(status(&f.tab), "diagnostic text: off");
    let rows = screen(&draw(&mut f.tab));
    assert!(!row_of(&rows, "let x = 1;").unwrap().contains("unused"));
    // The float: every diagnostic of the line, in full.
    keys(&mut f.tab, "gl");
    let p = f.tab.popup.as_ref().expect("diagnostics float");
    let t = p.buf.text();
    assert!(t.contains("warning fake 1:5\nunused variable `x`"), "{t}");
    assert!(t.contains("second note\nwith a detail line"), "{t}");
    keys(&mut f.tab, "q");
    keys(&mut f.tab, " re");
    assert!(f.tab.popup.is_some(), "<leader> r e opens it too");
    key(&mut f.tab, KeyCode::Esc);
    keys(&mut f.tab, "j");
    keys(&mut f.tab, "gl");
    assert!(
        status(&f.tab).starts_with("no diagnostics on line 2"),
        "{}",
        status(&f.tab)
    );
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 4. buffer picker, recent files, file tree ----------------------------------

#[test]
fn buffer_picker_is_most_recent_first_and_recent_files_persist() {
    let mut f = fixture("mru", None);
    let (a, b, c) = (
        f.dir.join("a.txt"),
        f.dir.join("b.txt"),
        f.dir.join("c.txt"),
    );
    for p in [&a, &b, &c] {
        fs::write(p, "x\n").unwrap();
    }
    for p in [&a, &b, &c] {
        f.tab.open_path(p);
        f.tab.poll();
    }
    f.tab.open_path(&a);
    f.tab.poll();
    keys(&mut f.tab, " ,");
    let labels: Vec<String> = f
        .tab
        .picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|i| i.label.clone())
        .collect();
    assert_eq!(labels, vec!["a.txt", "c.txt", "b.txt"], "last used first");
    key(&mut f.tab, KeyCode::Down);
    key(&mut f.tab, KeyCode::Enter);
    assert_eq!(f.tab.active_buffer().unwrap().path, c);
    assert_eq!(f.tab.recent_files(), &[c.clone(), a.clone(), b.clone()][..]);
    // Saved with the workspace, back after a reload.
    ex(&mut f.tab, ":wsave w");
    f.tab.recent.clear();
    ex(&mut f.tab, ":wload w");
    assert_eq!(f.tab.recent_files().len(), 3);
    keys(&mut f.tab, " rm");
    let p = f.tab.picker.as_ref().expect("recent files picker");
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.items[0].label, "c.txt");
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn file_tree_creates_renames_and_deletes_with_buffers_following() {
    let mut f = fixture("tree", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "alpha\n").unwrap();
    f.tab.open_path(&a);
    // Root the sidebar at the project directory.
    ex(&mut f.tab, &format!(":Lex {}", f.dir.display()));
    assert!(f.tab.explorer_focused);
    // `a`: a new file, opened; `a` with a trailing `/`: a directory.
    keys(&mut f.tab, "a");
    keys(&mut f.tab, "src/new.rs");
    key(&mut f.tab, KeyCode::Enter);
    let new = f.dir.join("src/new.rs");
    assert!(new.is_file(), "{}", status(&f.tab));
    assert_eq!(f.tab.active_buffer().unwrap().path, new);
    // The cursor is on `src/new.rs`: the new directory goes beside it.
    f.tab.explorer_focused = true;
    keys(&mut f.tab, "a");
    keys(&mut f.tab, "docs/");
    key(&mut f.tab, KeyCode::Enter);
    assert!(f.dir.join("src/docs").is_dir(), "{}", status(&f.tab));
    // `r` on a.txt, while it is open and dirty: the buffer follows.
    f.tab.open_path(&a);
    f.tab.explorer_focused = false;
    keys(&mut f.tab, "A!");
    key(&mut f.tab, KeyCode::Esc);
    f.tab.explorer_focused = true;
    let ex_ = f.tab.explorer.as_mut().unwrap();
    ex_.refresh();
    ex_.cursor = ex_
        .entries
        .iter()
        .position(|e| e.path == a)
        .expect("a.txt row");
    keys(&mut f.tab, "r");
    for _ in 0.."a.txt".len() {
        key(&mut f.tab, KeyCode::Backspace);
    }
    keys(&mut f.tab, "b.txt");
    key(&mut f.tab, KeyCode::Enter);
    let b = f.dir.join("b.txt");
    assert!(b.is_file() && !a.exists(), "{}", status(&f.tab));
    let buf = f
        .tab
        .buffers
        .iter()
        .find(|x| x.path == b)
        .expect("the buffer followed");
    assert_eq!(buf.text(), "alpha!\n", "unsaved text kept");
    assert!(f.tab.buffers.iter().all(|x| x.path != a));
    // `y`: the path to the clipboard.
    keys(&mut f.tab, "y");
    assert_eq!(f.tab.registers.get(None), b.display().to_string());
    // `d` asks, `y` deletes, its buffer closes.
    keys(&mut f.tab, "d");
    assert!(f.tab.tree_prompt.is_some());
    key(&mut f.tab, KeyCode::Char('y'));
    assert!(!b.exists());
    assert!(
        f.tab.buffers.iter().all(|x| x.path != b),
        "the buffer closed"
    );
    // `d` then anything else keeps it.
    let docs = f.dir.join("src/docs");
    let ex_ = f.tab.explorer.as_mut().unwrap();
    ex_.cursor = ex_.entries.iter().position(|e| e.path == docs).unwrap();
    keys(&mut f.tab, "dn");
    assert!(docs.is_dir());
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 6. the large-file guard ------------------------------------------------------

/// A 3 MB Rust file, written to the fixture dir.
fn large_rs(f: &Fx) -> (PathBuf, usize) {
    let big = f.dir.join("big.rs");
    let line = "fn f() { let x = (1, [2, 3]); } // filler filler filler\n";
    let text = line.repeat(3 * 1024 * 1024 / line.len() + 1);
    assert!(text.len() > 3 * 1024 * 1024);
    fs::write(&big, &text).unwrap();
    (big, text.len())
}

/// Plain mode is what makes the open cheap (no grammar, no folds, no
/// LSP); how long it takes is `probe_large_file_open`.
#[test]
fn a_large_file_opens_plain_and_set_lsp_reenables() {
    let mut f = fixture("large", None);
    let (big, _) = large_rs(&f);
    f.tab.open_path(&big);
    let b = f.tab.active_buffer().unwrap();
    assert!(b.plain_mode().is_some());
    assert!(!b.folding(), "no folds in plain mode");
    assert!(b.lsp.is_none());
    let mut term = Terminal::new(TestBackend::new(300, 10)).unwrap();
    term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
    let rows = screen(term.backend().buffer());
    assert!(
        rows.iter()
            .any(|r| r.contains("large file (3.0 MB): plain mode")),
        "{rows:#?}"
    );
    ex(&mut f.tab, ":set lsp");
    let b = f.tab.active_buffer().unwrap();
    assert!(b.plain_mode().is_none());
    assert!(b.folding());
    assert!(status(&f.tab).starts_with("plain mode off"));
    let _ = fs::remove_dir_all(&f.dir);
}

/// PROBE (not a gate): opening the 3 MB file (plain mode); the plan's
/// budget is 100 ms in release. `cargo test --release -p
/// kludge-tab-editor probe_large_file_open -- --ignored --nocapture`.
#[test]
#[ignore]
fn probe_large_file_open() {
    let mut f = fixture("large-probe", None);
    let (big, len) = large_rs(&f);
    let t0 = Instant::now();
    f.tab.open_path(&big);
    let took = t0.elapsed();
    assert!(f.tab.active_buffer().unwrap().plain_mode().is_some());
    println!(
        "PROBE large-file open: {:.1} ms for {len} bytes (budget 100 ms release)",
        took.as_secs_f64() * 1e3
    );
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- auto comments, send selection, increments --------------------------------------

struct FakeAgent(String);

impl kludge_tab_api::OneShotAgent for FakeAgent {
    fn ask(
        &self,
        prompt: String,
    ) -> Result<std::sync::mpsc::Receiver<kludge_tab_api::OneShotMsg>, String> {
        assert!(
            prompt.contains("Rust") && prompt.contains("`///`"),
            "{prompt}"
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(kludge_tab_api::OneShotMsg::Agent("fake".into()));
        let _ = tx.send(kludge_tab_api::OneShotMsg::Token(self.0.clone()));
        let _ = tx.send(kludge_tab_api::OneShotMsg::Done);
        Ok(rx)
    }
}

#[test]
fn auto_comments_preview_then_apply_or_discard() {
    let mut f = fixture("comments", None);
    let a = f.dir.join("a.rs");
    fs::write(
        &a,
        "use x;\n\nfn add(a: i32) -> i32 {\n    a + 1\n}\n\nfn other() {}\n",
    )
    .unwrap();
    f.tab.open_path(&a);
    // No agent: says so.
    keys(&mut f.tab, "2j tc");
    assert!(status(&f.tab).contains("no agent"), "{}", status(&f.tab));
    f.tab.set_agent(Arc::new(FakeAgent(
        "```rust\n/// Adds one.\nfn add(a: i32) -> i32 {\n    a + 1\n}\n```".into(),
    )));
    keys(&mut f.tab, " tc");
    assert!(
        settle(&mut f.tab, |t| t.popup.is_some()),
        "{}",
        status(&f.tab)
    );
    let diff = f.tab.popup.as_ref().unwrap().buf.text();
    assert!(diff.contains("+/// Adds one.\n"), "{diff}");
    keys(&mut f.tab, "n");
    assert!(f.tab.popup.is_none());
    assert!(!active_text(&f.tab).contains("Adds one"));
    keys(&mut f.tab, " tc");
    assert!(settle(&mut f.tab, |t| t.popup.is_some()));
    keys(&mut f.tab, "y");
    assert_eq!(
        active_text(&f.tab),
        "use x;\n\n/// Adds one.\nfn add(a: i32) -> i32 {\n    a + 1\n}\n\nfn other() {}\n"
    );
    keys(&mut f.tab, "u");
    assert!(!active_text(&f.tab).contains("Adds one"), "one undo step");
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn visual_selection_goes_to_the_chat_and_the_terminal() {
    let mut f = fixture("send", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "alpha beta\ngamma\n").unwrap();
    f.tab.open_path(&a);
    while f.tab.take_pending_action().is_some() {}
    keys(&mut f.tab, "wve");
    keys(&mut f.tab, " ta");
    match f.tab.take_pending_action() {
        Some(TabAction::AttachToChat(Attachment::Text { label, body })) => {
            assert_eq!(body, "beta");
            assert!(label.ends_with("a.txt:1-1"), "{label}");
        }
        other => panic!("{:?}", other.is_some()),
    }
    assert_eq!(
        f.tab.active_buffer().unwrap().editor.mode,
        edtui::EditorMode::Normal
    );
    keys(&mut f.tab, "Vj");
    keys(&mut f.tab, " tt");
    match f.tab.take_pending_action() {
        Some(TabAction::SendToTerminal(t)) => assert_eq!(t, "alpha beta\ngamma"),
        other => panic!("{:?}", other.is_some()),
    }
    // Outside visual mode: a hint, no action.
    keys(&mut f.tab, " ta");
    assert!(f.tab.take_pending_action().is_none());
    assert!(status(&f.tab).starts_with("select something first"));
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn leader_increment_takes_a_count() {
    let mut f = fixture("incr", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "x = 0x0f and 7\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, " =");
    assert_eq!(active_text(&f.tab), "x = 0x10 and 7\n");
    keys(&mut f.tab, "w");
    keys(&mut f.tab, "5 =");
    assert_eq!(active_text(&f.tab), "x = 0x10 and 12\n");
    keys(&mut f.tab, "3 -");
    assert_eq!(active_text(&f.tab), "x = 0x10 and 9\n");
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn colorscheme_trim_and_editorconfig_at_the_tab() {
    let mut f = fixture("ec", None);
    fs::write(
        f.dir.join(".editorconfig"),
        "root = true\n[*.c]\nindent_style = tab\ntrim_trailing_whitespace = true\n",
    )
    .unwrap();
    let c = f.dir.join("a.c");
    fs::write(&c, "int f() {\n}\n").unwrap();
    f.tab.open_path(&c);
    keys(&mut f.tab, "A");
    key(&mut f.tab, KeyCode::Enter);
    keys(&mut f.tab, "x;  ");
    key(&mut f.tab, KeyCode::Esc);
    assert_eq!(
        active_text(&f.tab),
        "int f() {\n\tx;  \n}\n",
        ".editorconfig: a tab"
    );
    ex(&mut f.tab, ":w");
    assert_eq!(
        fs::read_to_string(&c).unwrap(),
        "int f() {\n\tx;\n}\n",
        "trimmed on save"
    );
    ex(&mut f.tab, ":colorscheme gruvbox-dark");
    assert_eq!(status(&f.tab), "colorscheme gruvbox-dark");
    assert_eq!(f.tab.theme.name, "gruvbox-dark");
    ex(&mut f.tab, ":colorscheme nope");
    assert!(status(&f.tab).starts_with("unknown theme"));
    ex(&mut f.tab, ":set nott");
    assert!(
        !f.tab.active_buffer().unwrap().trims_on_save()
            || f.tab
                .active_buffer()
                .unwrap()
                .editorconfig()
                .trim_trailing_whitespace
                == Some(true)
    );
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 8. the `?` modal lists every new key ----------------------------------------

#[test]
fn help_lists_every_pass_two_key() {
    let f = fixture("help2", None);
    let mut all = String::new();
    for s in f.tab.help_sections() {
        for (k, d) in s.bindings {
            all.push_str(&format!("{k} {d}\n"));
        }
    }
    for want in [
        "]c / [c",
        "<leader> g s",
        "<leader> g r",
        "<leader> g p",
        "<leader> g b",
        "<leader> g l",
        "<leader> r h",
        "<leader> r v",
        "<leader> r e",
        "gl",
        "<leader> ,",
        "<leader> r m",
        "gv",
        "gi",
        "g; / g,",
        ":g/pat/cmd",
        ":norm",
        ":sort",
        "<leader> = / <leader> -",
        ":set so=N",
        ":set cuc",
        ":set tt",
        ":set bri",
        ":set lsp",
        ":colorscheme",
        "={motion}",
        "gq{motion}",
        "gqq",
        "= / gq",
        "Tab / S-Tab",
        "<leader> t c",
        "<leader> t f",
        "<leader> t a",
        "<leader> t t",
        "<leader> t d",
        "<leader> t n",
        "<leader> t w",
        "[editor] note_links",
    ] {
        assert!(all.contains(want), "`{want}` missing from the ? modal");
    }
    // The file tree's edit keys, in its own table.
    let tree = f
        .tab
        .help_sections()
        .into_iter()
        .find(|s| s.title == "Editor - file explorer (sidebar)")
        .unwrap();
    for k in ["a", "r", "d", "y"] {
        assert!(tree.bindings.iter().any(|(key, _)| *key == k), "{k}");
    }
    let leader: Vec<&str> = LEADER_TREE.iter().map(|(c, _)| *c).collect();
    for want in [
        ",", "=", "-", "g s", "g r", "g p", "g b", "g l", "r h", "r v", "r e", "r m", "t c", "t f",
        "t a", "t t", "t p", "t d", "t n", "t w",
    ] {
        assert!(leader.contains(&want), "`{want}` missing from LEADER_TREE");
    }
    // The which-key sheet has the git group.
    let sheet = leader_sheet(' ', false, &["g"]);
    assert_eq!(sheet.title, "Space g  git");
    assert_eq!(sheet.entries.len(), 5);
    // No capital chords: `g B` / `t C` / `t S` became `g l` / `t f` / `t p`.
    // (A one-letter token; `Tab` is a key name.)
    let capital = |t: &str| t.len() == 1 && t.chars().all(|ch| ch.is_ascii_uppercase());
    assert!(
        leader.iter().all(|c| !c.split_whitespace().any(capital)),
        "{leader:?}"
    );
}
