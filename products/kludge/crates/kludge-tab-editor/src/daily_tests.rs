//! Plan tests 7-10 (editor daily-driver pass) at the tab level: project
//! replace through `apply_replace`, the LSP group against a fake server
//! (a Python script; skipped without `python3`), the jump list, global
//! marks across a workspace reload, and the `?` modal listing every new
//! key.
use super::*;
use kludge_lsp::ServerSpec;
use kludge_storage::StorageResult;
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

/// A language server offering rename / references / formatting / both
/// symbol requests, with one diagnostic per line 0 and 1 on open; and
/// (5.13) hover and the go-to family. A definition asked on line 2 or 5
/// answers `null`, on line 3 an error (`boom`), on line 4 only once the
/// test creates `gate` beside the file; any other line `b.fake` (0, 0).
/// Declaration: `b.fake` (0, 2) as a link; type definition `b.fake` (0, 1);
/// implementation: two locations.
const FAKE: &str = r#"
import sys, json, os, time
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
    buri = uri.rsplit('/', 1)[0] + '/b.fake'
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'capabilities': {
            'textDocumentSync': 1, 'renameProvider': True, 'referencesProvider': True,
            'documentFormattingProvider': True, 'documentSymbolProvider': True,
            'workspaceSymbolProvider': True, 'hoverProvider': True, 'definitionProvider': True,
            'declarationProvider': True, 'typeDefinitionProvider': True,
            'implementationProvider': True}}})
    elif m == 'textDocument/hover':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'contents': 'the hover text'}})
    elif m == 'textDocument/definition':
        line = p['position']['line']
        if line in (2, 5):
            send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
        elif line == 3:
            send({'jsonrpc': '2.0', 'id': body['id'], 'error': {'code': -32603, 'message': 'boom'}})
        else:
            if line == 4:
                gate = os.path.join(os.path.dirname(uri[len('file://'):]), 'gate')
                while not os.path.exists(gate):
                    time.sleep(0.01)
            send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'uri': buri, 'range': rng(0, 3 if line == 4 else 0, 4)}})
    elif m == 'textDocument/declaration':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [{'targetUri': buri,
            'targetRange': rng(0, 0, 5), 'targetSelectionRange': rng(0, 2, 3)}]})
    elif m == 'textDocument/typeDefinition':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'uri': buri, 'range': rng(0, 1, 2)}})
    elif m == 'textDocument/implementation':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [
            {'uri': uri, 'range': rng(0, 4, 10)}, {'uri': buri, 'range': rng(0, 0, 3)}]})
    elif m == 'shutdown':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
    elif m == 'exit':
        sys.exit(0)
    elif m == 'textDocument/didOpen' and uri.endswith('a.fake'):
        send({'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {'uri': uri, 'diagnostics': [
            {'range': rng(0, 3, 6), 'message': 'first', 'severity': 1},
            {'range': rng(1, 0, 3), 'message': 'second', 'severity': 2}]}})
    elif m == 'textDocument/rename':
        n = p['newName']
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'changes': {
            uri: [{'range': rng(0, 3, 6), 'newText': n}, {'range': rng(1, 0, 3), 'newText': n}],
            buri: [{'range': rng(0, 0, 3), 'newText': n}]}}})
    elif m == 'textDocument/references':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [
            {'uri': uri, 'range': rng(0, 3, 6)}, {'uri': buri, 'range': rng(0, 0, 3)}]})
    elif m == 'textDocument/formatting':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [{'range': rng(0, 0, 0), 'newText': '// fmt\n'}]})
    elif m == 'textDocument/documentSymbol':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [{'name': 'foo', 'kind': 12,
            'range': rng(0, 0, 11), 'selectionRange': rng(0, 3, 6),
            'children': [{'name': 'inner', 'kind': 13, 'range': rng(0, 9, 10), 'selectionRange': rng(0, 9, 10)}]}]})
    elif m == 'workspace/symbol':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': [{'name': 'foo', 'kind': 12,
            'location': {'uri': 'file:///tmp/b.fake', 'range': rng(0, 0, 3)}}]})
    elif 'id' in body:
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
"#;

/// A server that only syncs text: every optional request is missing.
const BARE: &str = r#"
import sys, json
inp, out = sys.stdin.buffer, sys.stdout.buffer
def send(msg):
    b = json.dumps(msg).encode()
    out.write(b'Content-Length: %d\r\n\r\n' % len(b) + b)
    out.flush()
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
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': {'capabilities': {'textDocumentSync': 1}}})
    elif m == 'exit':
        sys.exit(0)
    elif 'id' in body:
        send({'jsonrpc': '2.0', 'id': body['id'], 'result': None})
"#;

fn have_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_ok_and(|s| s.success())
}

struct Fx {
    tab: EditorTab,
    dir: PathBuf,
    kv: Arc<MemKv>,
    _rt: tokio::runtime::Runtime,
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kludge-ed-daily-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(dir).unwrap()
}

fn fixture(name: &str, server: Option<&'static str>) -> Fx {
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
    let tab = EditorTab::new(
        Arc::new(lsp),
        Arc::new(Config::default()),
        kv.clone(),
        None,
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    Fx {
        tab,
        dir,
        kv,
        _rt: rt,
    }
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

/// Poll until `done` (or ten seconds).
fn settle(tab: &mut EditorTab, done: impl Fn(&EditorTab) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        tab.poll();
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

fn buf_status(tab: &EditorTab) -> String {
    tab.active_buffer()
        .and_then(|b| b.status.as_ref().map(|s| s.0.clone()))
        .unwrap_or_default()
}

// ---- 7. project replace ---------------------------------------------------

#[test]
fn project_replace_hits_an_open_dirty_buffer_and_an_unopened_file() {
    let mut f = fixture("replace", None);
    let a = f.dir.join("a.txt");
    let b = f.dir.join("b.txt");
    fs::write(&a, "foo one\nfoo two\nfoo three").unwrap();
    fs::write(&b, "x foo\nfoo y").unwrap();
    f.tab.open_path(&a);
    // Dirty it first: the replace must land on the unsaved text.
    keys(&mut f.tab, "GA!");
    key(&mut f.tab, KeyCode::Esc);
    assert!(f.tab.active_buffer().unwrap().dirty);
    let spec = kludge_tab_api::ReplaceSpec {
        pattern: "foo".into(),
        literal: false,
        replacement: "bar".into(),
        files: vec![
            // Row 1 excluded in the preview: only rows 0 and 2.
            kludge_tab_api::ReplaceFile {
                path: a.clone(),
                rows: vec![0, 2],
            },
            kludge_tab_api::ReplaceFile {
                path: b.clone(),
                rows: vec![0, 1],
            },
        ],
    };
    let msg = f.tab.apply_replace(&spec).unwrap();
    assert_eq!(msg, "2 files, 4 replacements");
    assert_eq!(active_text(&f.tab), "bar one\nfoo two\nbar three!");
    assert_eq!(
        fs::read_to_string(&b).unwrap(),
        "x bar\nbar y",
        "the unopened file is written"
    );
    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        "foo one\nfoo two\nfoo three",
        "the open buffer is not saved behind the user's back"
    );
    keys(&mut f.tab, "u");
    assert_eq!(
        active_text(&f.tab),
        "foo one\nfoo two\nfoo three!",
        "one undo per buffer"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 8. LSP -------------------------------------------------------------------

fn lsp_fixture(name: &str) -> Option<(Fx, PathBuf, PathBuf)> {
    if !have_python() {
        eprintln!("skipped: no python3");
        return None;
    }
    let f = fixture(name, Some(FAKE));
    let a = f.dir.join("a.fake");
    let b = f.dir.join("b.fake");
    fs::write(&a, "fn foo() {}\nfoo();").unwrap();
    fs::write(&b, "foo();\n").unwrap();
    Some((f, a, b))
}

#[test]
fn rename_applies_across_files_including_an_unopened_one() {
    let Some((mut f, a, b)) = lsp_fixture("rename") else {
        return;
    };
    f.tab.open_path(&a);
    f.tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(0, 3);
    keys(&mut f.tab, " rn");
    assert_eq!(
        f.tab.rename_prompt.as_deref(),
        Some("foo"),
        "prefilled with the symbol"
    );
    for _ in 0..3 {
        key(&mut f.tab, KeyCode::Backspace);
    }
    keys(&mut f.tab, "bar");
    key(&mut f.tab, KeyCode::Enter);
    assert!(
        settle(&mut f.tab, |t| active_text(t) == "fn bar() {}\nbar();"),
        "open buffer renamed: {:?} / {:?}",
        active_text(&f.tab),
        f.tab.status.as_ref().map(|s| s.0.clone())
    );
    assert_eq!(
        fs::read_to_string(&b).unwrap(),
        "bar();\n",
        "unopened file written"
    );
    assert!(
        f.tab
            .status
            .as_ref()
            .is_some_and(|s| s.0.contains("3 edit(s) in 2 file(s)"))
    );
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn references_pick_and_jump_records_the_jump() {
    let Some((mut f, a, b)) = lsp_fixture("refs") else {
        return;
    };
    f.tab.open_path(&a);
    f.tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(0, 3);
    keys(&mut f.tab, "gr");
    assert!(
        settle(&mut f.tab, |t| t.picker.is_some()),
        "{:?}",
        buf_status(&f.tab)
    );
    let p = f.tab.picker.as_ref().unwrap();
    assert_eq!(p.items.len(), 2);
    assert_eq!(p.items[1].label, "foo();");
    key(&mut f.tab, KeyCode::Down);
    key(&mut f.tab, KeyCode::Enter);
    assert!(f.tab.picker.is_none());
    assert_eq!(f.tab.active_buffer().unwrap().path, b);
    assert_eq!(f.tab.jump_entries(), vec![(a.clone(), 0, 3)]);
    keys(&mut f.tab, " [");
    assert_eq!(
        f.tab.active_buffer().unwrap().path,
        a,
        "<leader> [ goes back"
    );
    keys(&mut f.tab, " ]");
    assert_eq!(
        f.tab.active_buffer().unwrap().path,
        b,
        "<leader> ] forward again"
    );
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn formatting_symbols_and_format_on_save_filter() {
    let Some((mut f, a, _b)) = lsp_fixture("fmt") else {
        return;
    };
    f.tab.open_path(&a);
    keys(&mut f.tab, " rf");
    assert!(
        settle(&mut f.tab, |t| active_text(t).starts_with("// fmt\n")),
        "{}",
        buf_status(&f.tab)
    );
    keys(&mut f.tab, "u");
    assert_eq!(
        active_text(&f.tab),
        "fn foo() {}\nfoo();",
        "formatting undoes in one step"
    );

    keys(&mut f.tab, " rs");
    assert!(settle(&mut f.tab, |t| t.picker.is_some()));
    let labels: Vec<String> = f
        .tab
        .picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|i| i.label.clone())
        .collect();
    assert_eq!(labels, vec!["foo", "  inner"]);
    key(&mut f.tab, KeyCode::Esc);

    f.tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(0, 3);
    keys(&mut f.tab, " rw");
    assert!(settle(&mut f.tab, |t| t.picker.is_some()));
    assert!(
        f.tab.picker.as_ref().unwrap().items[0]
            .detail
            .contains("b.fake:1")
    );
    key(&mut f.tab, KeyCode::Esc);

    // format_on_save = ["rs"]: a .fake file is left alone on :w.
    f.tab.format_on_save = kludge_config::FormatOnSave::Exts(vec!["rs".into()]);
    for b in f.tab.buffers.iter_mut() {
        prep(b, &f.tab.registers, true, true, &f.tab.format_on_save);
    }
    keys(&mut f.tab, ":w");
    key(&mut f.tab, KeyCode::Enter);
    idle(&mut f.tab, Duration::from_millis(300));
    assert_eq!(fs::read_to_string(&a).unwrap(), "fn foo() {}\nfoo();");
    // ["fake"]: formatted and written again.
    f.tab.format_on_save = kludge_config::FormatOnSave::Exts(vec!["fake".into()]);
    for b in f.tab.buffers.iter_mut() {
        prep(b, &f.tab.registers, true, true, &f.tab.format_on_save);
    }
    keys(&mut f.tab, ":w");
    key(&mut f.tab, KeyCode::Enter);
    let path = a.clone();
    assert!(settle(&mut f.tab, move |_| fs::read_to_string(&path)
        .is_ok_and(|t| t.starts_with("// fmt"))));
    let _ = fs::remove_dir_all(&f.dir);
}

/// Keep polling for `d` (an answer that must *not* arrive).
fn idle(tab: &mut EditorTab, d: Duration) {
    let t0 = Instant::now();
    while t0.elapsed() < d {
        tab.poll();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn diagnostics_list_and_bracket_d_wraps() {
    let Some((mut f, a, _b)) = lsp_fixture("diag") else {
        return;
    };
    f.tab.open_path(&a);
    // Diagnostics drain in `Tab::poll` (never in render).
    settle(&mut f.tab, |t| {
        t.active_buffer()
            .and_then(|b| b.lsp.as_ref())
            .is_some_and(|d| d.diagnostics().len() == 2)
    });
    assert_eq!(
        f.tab
            .active_buffer()
            .and_then(|b| b.lsp.as_ref())
            .map(|d| d.diagnostics().len()),
        Some(2)
    );
    keys(&mut f.tab, "]d");
    assert_eq!(f.tab.cursor(), Some((0, 3)));
    keys(&mut f.tab, "]d");
    assert_eq!(f.tab.cursor(), Some((1, 0)));
    keys(&mut f.tab, "]d");
    assert_eq!(f.tab.cursor(), Some((0, 3)), "]d wraps");
    keys(&mut f.tab, "[d");
    assert_eq!(f.tab.cursor(), Some((1, 0)), "[d wraps back");
    keys(&mut f.tab, " rl");
    let p = f.tab.picker.as_ref().expect("diagnostics picker");
    assert_eq!(p.items.len(), 2);
    assert!(p.items[0].label.starts_with("E first"));
    key(&mut f.tab, KeyCode::Down);
    key(&mut f.tab, KeyCode::Up);
    key(&mut f.tab, KeyCode::Enter);
    assert_eq!(f.tab.cursor(), Some((0, 3)));
    let _ = fs::remove_dir_all(&f.dir);
}

/// Go to definition joined the lsp group (`<leader> r d`; `<leader> d` is
/// the debug group now) and the diagnostics list moved to `r l`. No
/// server: `r d` reaches the buffer's definition request (its "no
/// language server" line, then - after the poll found nothing in the file
/// or the index - the full why), `r l` the diagnostics list (its empty
/// line), and neither opens the other.
#[test]
fn leader_r_d_requests_definition_and_r_l_lists_diagnostics() {
    let mut f = fixture("r-d-r-l", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "one\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, " rd");
    assert_eq!(
        buf_status(&f.tab),
        "definition: no language server for this file",
        "r d: definition"
    );
    f.tab.poll();
    assert_eq!(
        buf_status(&f.tab),
        "no definition for `one`: no language server for this file; not in this file or the code index"
    );
    assert!(f.tab.picker.is_none());
    assert!(
        !f.tab
            .status
            .as_ref()
            .is_some_and(|s| s.0.contains("diagnostics in")),
        "r d is not the diagnostics list"
    );
    keys(&mut f.tab, " rl");
    assert_eq!(
        f.tab.status.as_ref().map(|s| s.0.as_str()),
        Some("no diagnostics in open buffers"),
        "r l: the diagnostics list"
    );
    // `<leader> d` alone is the debug group, not a definition request.
    keys(&mut f.tab, " d");
    assert!(f.tab.leader_d_pending);
    key(&mut f.tab, KeyCode::Esc);
    assert!(!f.tab.leader_d_pending);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn a_server_without_the_capability_says_so() {
    if !have_python() {
        eprintln!("skipped: no python3");
        return;
    }
    let mut f = fixture("bare", Some(BARE));
    let a = f.dir.join("a.fake");
    fs::write(&a, "fn foo() {}").unwrap();
    f.tab.open_path(&a);
    f.tab.active_buffer_mut().unwrap().editor.cursor = edtui::Index2::new(0, 3);
    keys(&mut f.tab, " rn");
    key(&mut f.tab, KeyCode::Enter);
    assert!(
        settle(&mut f.tab, |t| buf_status(t)
            == "LSP: this server has no rename"),
        "{}",
        buf_status(&f.tab)
    );
    keys(&mut f.tab, " rf");
    assert!(settle(&mut f.tab, |t| buf_status(t)
        == "LSP: this server has no formatting"));
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 9. jump list, global marks ---------------------------------------------

#[test]
fn jump_list_walks_and_global_marks_survive_a_workspace_reload() {
    let mut f = fixture("marks", None);
    let a = f.dir.join("a.txt");
    let b = f.dir.join("b.txt");
    let text: String = (0..30).map(|i| format!("line {i}\n")).collect();
    fs::write(&a, &text).unwrap();
    fs::write(&b, "  other\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, "5G");
    keys(&mut f.tab, "G");
    assert_eq!(
        f.tab.jump_entries().iter().map(|l| l.1).collect::<Vec<_>>(),
        vec![0, 4]
    );
    keys(&mut f.tab, " [");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(4));
    keys(&mut f.tab, " [");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(0));
    keys(&mut f.tab, " ]");
    assert_eq!(f.tab.cursor().map(|c| c.0), Some(4));

    keys(&mut f.tab, "llmA");
    f.tab.open_path(&b);
    keys(&mut f.tab, "'A");
    assert_eq!(f.tab.active_buffer().unwrap().path, a);
    assert_eq!(
        f.tab.cursor(),
        Some((4, 0)),
        "'A: the line, first non-blank"
    );
    f.tab.open_path(&b);
    keys(&mut f.tab, "`A");
    assert_eq!(f.tab.cursor(), Some((4, 2)), "`A: exact");

    keys(&mut f.tab, ":wsave w1");
    key(&mut f.tab, KeyCode::Enter);
    f.tab.global_marks.clear();
    keys(&mut f.tab, ":wload w1");
    key(&mut f.tab, KeyCode::Enter);
    assert_eq!(
        f.tab.global_marks.get(&'A'),
        Some(&(a.clone(), 4, 2)),
        "global mark persisted"
    );
    assert!(f.kv.len(WORKSPACES_TREE).unwrap() >= 1);
    let _ = fs::remove_dir_all(&f.dir);
}

#[test]
fn registers_are_shared_across_buffers() {
    let mut f = fixture("regs", None);
    let a = f.dir.join("a.txt");
    let b = f.dir.join("b.txt");
    fs::write(&a, "alpha\n").unwrap();
    fs::write(&b, "beta\n").unwrap();
    f.tab.open_path(&a);
    keys(&mut f.tab, "\"qyy");
    f.tab.open_path(&b);
    keys(&mut f.tab, "\"qp");
    assert_eq!(active_text(&f.tab), "beta\nalpha\n");
    let _ = fs::remove_dir_all(&f.dir);
}

// ---- 10. the `?` modal lists every new key ------------------------------------

#[test]
fn help_lists_every_new_key() {
    let f = fixture("help", None);
    let mut all = String::new();
    for s in f.tab.help_sections() {
        for (k, d) in s.bindings {
            all.push_str(k);
            all.push(' ');
            all.push_str(d);
            all.push('\n');
        }
    }
    for want in [
        "gcc",
        "gc{motion}",
        "ys{motion}{char}",
        "yss{char}",
        "cs{old}{new}",
        "ds{char}",
        "S{char}",
        "ip / ap",
        "it / at",
        "ia / aa",
        ":s/pat/rep/",
        "\"{a-z}",
        "\"{A-Z}",
        "\"0",
        "\"_",
        ":reg",
        "q{a-z}",
        "@{a-z} / @@",
        "m{a-z}",
        "m{A-Z}",
        "'' / ``",
        "]d / [d",
        "gr",
        "<leader> r n",
        "<leader> r r",
        "<leader> r f",
        "<leader> r s",
        "<leader> r w",
        "<leader> r d",
        "<leader> r t",
        "<leader> r i",
        "<leader> r l",
        "<leader> [",
        "<leader> v",
        "auto_pairs",
        "auto_indent",
        // 5.13: the go-to keys and the case operators.
        "gd",
        "gD",
        "gy",
        "gf",
        "gx",
        "gu / gU",
        "g~",
        "K",
        "u / U / ~",
    ] {
        assert!(all.contains(want), "`{want}` missing from the ? modal");
    }
    let leader: Vec<&str> = LEADER_TREE.iter().map(|(c, _)| *c).collect();
    for want in [
        "r n", "r r", "r f", "r s", "r w", "r d", "r t", "r i", "r l", "v", "[", "]",
    ] {
        assert!(leader.contains(&want), "`{want}` missing from LEADER_TREE");
    }
    let sheet = leader_sheet(' ', false, &["r"]);
    // n r f s w d t i l, and pass 2's h v e m.
    assert_eq!(
        sheet.entries.len(),
        13,
        "the which-key sheet lists the lsp group"
    );
}

// ---- uniform leader -------------------------------------------------------

/// The uniform leader in a buffer: `<leader> p` posts the profile
/// picker (a shifted `P` does not: no capital bindings), `<leader> b` is
/// the previous pane (was `N`, and `p` before that), `<leader> n` the
/// next, and the global chords post their actions.
#[test]
fn leader_p_is_the_picker_and_b_the_previous_pane() {
    let mut f = fixture("uniform-leader", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "one\n").unwrap();
    f.tab.open_path(&a);
    f.tab.split_active(SplitDir::Vertical, None);
    let first = f.tab.active_leaf;
    keys(&mut f.tab, " p");
    assert!(
        matches!(
            f.tab.take_pending_action(),
            Some(TabAction::OpenProfilePicker)
        ),
        "<leader> p"
    );
    assert_eq!(f.tab.active_leaf, first, "<leader> p moves no pane");
    keys(&mut f.tab, " P");
    assert!(
        !matches!(
            f.tab.take_pending_action(),
            Some(TabAction::OpenProfilePicker)
        ),
        "<leader> P is not the picker any more"
    );
    assert_eq!(f.tab.active_leaf, first, "<leader> P moves no pane");
    keys(&mut f.tab, " b");
    assert_ne!(
        f.tab.active_leaf, first,
        "<leader> b moved to the previous pane"
    );
    keys(&mut f.tab, " n");
    assert_eq!(f.tab.active_leaf, first, "<leader> n comes back");
    for c in ['f', '/', 'i', '2', 'c', 's', '?'] {
        keys(&mut f.tab, " ");
        key(&mut f.tab, KeyCode::Char(c));
        let got = f.tab.take_pending_action();
        let ok = match c {
            'f' | '/' => matches!(got, Some(TabAction::OpenSearch { .. })),
            'i' => matches!(got, Some(TabAction::FocusChat)),
            'c' => matches!(got, Some(TabAction::CycleChat)),
            's' => matches!(got, Some(TabAction::CycleTerminal)),
            '?' => matches!(got, Some(TabAction::OpenHelp)),
            _ => matches!(got, Some(TabAction::SwitchTab(1))),
        };
        assert!(ok, "<leader> {c}");
    }
}

/// `<leader> <leader>` in a buffer and in the explorer sidebar is the
/// global tab group: each letter posts `ActivateTab`, the sheet follows
/// (`+tab` on the first level, the letters on the second), a third leader
/// keeps the group, anything else cancels it without touching the text.
#[test]
fn the_double_leader_is_the_tab_group() {
    let mut f = fixture("tab-group", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "one two\n").unwrap();
    f.tab.open_path(&a);
    for (c, name) in [
        ('e', "editor"),
        ('g', "git"),
        ('h', "http"),
        ('c', "cloud"),
        ('n', "notes"),
        ('s', "settings"),
        ('f', "files"),
    ] {
        keys(&mut f.tab, " ");
        let top = f.tab.which_key().expect("leader pending");
        assert!(top.entries.iter().any(|e| e.key == "Space" && e.desc == "+tab"));
        keys(&mut f.tab, " ");
        let sheet = f.tab.which_key().expect("the tab group");
        assert_eq!(sheet.level, "leader/leader");
        assert_eq!(sheet.entries.len(), 8, "seven tabs and q quit");
        assert!(
            sheet
                .entries
                .iter()
                .any(|e| e.key == "q" && e.desc == "quit")
        );
        key(&mut f.tab, KeyCode::Char(c));
        assert!(
            matches!(f.tab.take_pending_action(), Some(TabAction::ActivateTab(n)) if n == name),
            "<leader> <leader> {c}"
        );
        assert!(f.tab.which_key().is_none());
    }
    // Three leaders keep the group; `x` then cancels and edits nothing.
    keys(&mut f.tab, "   ");
    assert_eq!(f.tab.which_key().map(|s| s.level), Some("leader/leader".into()));
    key(&mut f.tab, KeyCode::Char('x'));
    // (Opening the file may have queued an `IndexProject`; no tab jump.)
    while let Some(a) = f.tab.take_pending_action() {
        assert!(matches!(a, TabAction::IndexProject(_)), "x posted an action");
    }
    assert!(f.tab.which_key().is_none());
    assert!(f.tab.active_buffer().unwrap().text().starts_with("one two"), "x was not a delete");
    // `q` in the group is the shell's quit, posted back (the editor owns
    // the leader in a buffer); the text is untouched.
    keys(&mut f.tab, "  q");
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::RequestQuit)
    ));
    assert!(f.tab.which_key().is_none());
    assert!(f.tab.active_buffer().unwrap().text().starts_with("one two"));
    // The explorer sidebar answers it too.
    keys(&mut f.tab, " e");
    f.tab.explorer_focused = true;
    keys(&mut f.tab, "  g");
    assert!(matches!(f.tab.take_pending_action(), Some(TabAction::ActivateTab(n)) if n == "git"));
    keys(&mut f.tab, "  q");
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::RequestQuit)
    ));
}

/// `Backspace` (asked by the shell through `Tab::which_key_back`) takes a
/// leader group back to the leader's level, and the leader's level out;
/// the text is never touched, and the chords still work after it.
#[test]
fn backspace_walks_the_leader_back_one_level() {
    let mut f = fixture("wk-back", None);
    let a = f.dir.join("a.txt");
    fs::write(&a, "one two\n").unwrap();
    f.tab.open_path(&a);
    for group in ["w", "d", "t", "r", "m", "g", " "] {
        keys(&mut f.tab, " ");
        keys(&mut f.tab, group);
        let deep = f.tab.which_key().expect("a group pending").level;
        assert_ne!(deep, "leader", "{group:?}");
        assert!(f.tab.which_key_back(), "{group:?}");
        assert_eq!(
            f.tab.which_key().map(|s| s.level).as_deref(),
            Some("leader"),
            "{group:?}"
        );
        assert!(f.tab.which_key_back());
        assert!(
            f.tab.which_key().is_none(),
            "{group:?}: the top level cancels"
        );
        assert!(!f.tab.which_key_back(), "nothing pending: not ours");
    }
    // Back, then a chord of the leader's level still acts.
    keys(&mut f.tab, " w");
    assert!(f.tab.which_key_back());
    keys(&mut f.tab, " ");
    assert_eq!(
        f.tab.which_key().map(|s| s.level).as_deref(),
        Some("leader/leader")
    );
    key(&mut f.tab, KeyCode::Char('g'));
    assert!(matches!(f.tab.take_pending_action(), Some(TabAction::ActivateTab(n)) if n == "git"));
    assert!(f.tab.active_buffer().unwrap().text().starts_with("one two"));
    // The buffer's own `z` level is not the leader's.
    keys(&mut f.tab, "z");
    assert_eq!(f.tab.which_key().map(|s| s.level).as_deref(), Some("z"));
    assert!(!f.tab.which_key_back());
}

fn stop() -> DapEvent {
    DapEvent::Stopped {
        reason: StoppedReason::Breakpoint,
        thread_id: 1,
        file: None,
        line: None,
        description: None,
        text: None,
    }
}

/// A debugger stop asks the shell to bring the Editor forward (the
/// shell takes actions from every built tab, so this reaches the user
/// from the HTTP tab); the single action slot keeps an action already
/// pending instead of overwriting it.
#[test]
fn a_stop_posts_activate_tab() {
    let mut f = fixture("dap-stop", None);
    f.tab.apply_dap_event(stop());
    assert!(
        matches!(f.tab.take_pending_action(), Some(TabAction::ActivateTab(n)) if n == "Editor"),
        "a stop posts ActivateTab(Editor)"
    );
    assert!(f.tab.take_pending_action().is_none());

    // An action already pending (a key's `OpenInEditorTab`) is kept.
    let path = f.dir.join("a.rs");
    f.tab.pending_action = Some(TabAction::OpenInEditorTab(path.clone()));
    f.tab.apply_dap_event(stop());
    assert!(
        matches!(f.tab.take_pending_action(), Some(TabAction::OpenInEditorTab(p)) if p == path),
        "the pending action survives the stop"
    );
    assert!(f.tab.take_pending_action().is_none());

    // The `?` modal says so.
    let help = f.tab.help_sections();
    assert!(
        help.iter()
            .flat_map(|s| s.bindings.iter())
            .any(|(_, d)| d.contains("brings the Editor forward from any tab")),
        "the debug help names the stop"
    );
}

// ---- comments through the tab (`gcc`, `3gcc`, `gcip`) ------------------------

/// Open `name` holding `text` in a fresh tab, feed `ks` in normal mode;
/// the buffer's text and its status line after.
fn comment_through_tab(name: &str, text: &str, ks: &str) -> (String, String) {
    let mut f = fixture(&format!("gc-{}", name.replace('.', "_")), None);
    let p = f.dir.join(name);
    fs::write(&p, text).unwrap();
    f.tab.open_path(&p);
    keys(&mut f.tab, ks);
    let out = (active_text(&f.tab), buf_status(&f.tab));
    let _ = fs::remove_dir_all(&f.dir);
    out
}

#[test]
fn gcc_comments_a_python_file_through_the_tab() {
    let src = "def f():\n    a = 1\n    b = 2\n\nx = 3\n";
    let (t, s) = comment_through_tab("m.py", src, "gcc");
    assert_eq!(t, "# def f():\n    a = 1\n    b = 2\n\nx = 3\n");
    assert_eq!(s, "", "nothing alarming on the status line");
    let (t, _) = comment_through_tab("m.py", src, "3gcc");
    assert_eq!(t, "# def f():\n#     a = 1\n#     b = 2\n\nx = 3\n");
    let (t, _) = comment_through_tab("m.py", src, "gcip");
    assert_eq!(t, "# def f():\n#     a = 1\n#     b = 2\n\nx = 3\n");
    let (t, _) = comment_through_tab("m.py", src, "jVjgc");
    assert_eq!(t, "def f():\n    # a = 1\n    # b = 2\n\nx = 3\n");
    let (t, _) = comment_through_tab("m.py", src, "gcGgcG");
    assert_eq!(t, src, "a second gcG uncomments");
}

#[test]
fn gcc_comments_extension_less_build_files() {
    let (t, s) = comment_through_tab("Jenkinsfile", "pipeline {\n  agent any\n}\n", "gcc");
    assert_eq!(t, "// pipeline {\n  agent any\n}\n", "status: {s}");
    let (t, s) = comment_through_tab("Dockerfile", "FROM alpine\nRUN ls\n", "2gcc");
    assert_eq!(t, "# FROM alpine\n# RUN ls\n", "status: {s}");
}

#[test]
fn gcc_on_an_unknown_file_says_why() {
    let (t, s) = comment_through_tab("foo.zzz", "a\n", "gcc");
    assert_eq!(t, "a\n");
    assert_eq!(s, "no comment syntax for foo.zzz");
}

#[path = "goto_tests.rs"]
mod goto_tests;

// ---- the help comes from the tables ------------------------------------------

/// One source: the reference sections are `help.rs`'s tables, in order;
/// each Here section is one of them; the "most used" list is the
/// normal-mode table's head; a key is written once per table and once
/// across the normal-mode topic tables.
#[test]
fn the_help_is_derived_from_the_tables() {
    let mut f = fixture("help-derived", None);
    let sections = f.tab.help_sections();
    let titles: Vec<&str> = sections.iter().map(|s| s.title).collect();
    let want: Vec<&str> = crate::help::EDITOR_TABLES.iter().map(|t| t.title).collect();
    assert_eq!(titles, want);
    let mut seen_titles = want.clone();
    seen_titles.sort();
    seen_titles.dedup();
    assert_eq!(seen_titles.len(), want.len(), "a title is used twice");
    for t in crate::help::EDITOR_TABLES {
        let sec = sections.iter().find(|s| s.title == t.title).unwrap();
        assert_eq!(sec.bindings, t.here_section().bindings, "{}", t.title);
        assert!(t.here.starts_with("Here: "), "{}", t.here);
        assert!(!t.keys.is_empty(), "{}", t.title);
        let mut keys: Vec<&str> = t.keys.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n, "{} repeats a key", t.title);
    }
    // The normal-mode topics share no key.
    let mut normal: Vec<(&str, &str)> = crate::help::EDITOR_TABLES
        .iter()
        .filter(|t| t.here.starts_with("Here: normal mode"))
        .flat_map(|t| t.keys.iter().map(move |(k, _, _)| (*k, t.title)))
        .collect();
    normal.sort();
    for w in normal.windows(2) {
        assert_ne!(w[0].0, w[1].0, "{} and {} both write it", w[0].1, w[1].1);
    }
    // No version tags or old phase names in a row.
    for t in crate::help::EDITOR_TABLES {
        for (k, short, full) in t.keys {
            for text in [k, short, full] {
                assert!(
                    !text.contains("Phase") && !text.contains("Ctrl") && !text.contains("(8."),
                    "{}: {text}",
                    t.title
                );
            }
        }
    }
    let hints = f.tab.hints();
    assert!(!hints.is_empty() && hints.len() <= kludge_tab_api::MOST_USED);
    assert_eq!(hints, crate::help::NORMAL.hints()[..hints.len()].to_vec());
    // With no buffer open, the empty state; with one, normal mode.
    assert_eq!(f.tab.help_here().title, "Here: no buffer open");
    let p = f.dir.join("a.txt");
    fs::write(&p, "one\ntwo\n").unwrap();
    f.tab.open_path(&p);
    assert_eq!(f.tab.help_here().title, "Here: normal mode");
    assert_eq!(f.tab.hint_row(), crate::help::NORMAL.hints());
    keys(&mut f.tab, "i");
    assert_eq!(f.tab.help_here().title, "Here: insert mode");
    key(&mut f.tab, KeyCode::Esc);
    keys(&mut f.tab, ":");
    assert_eq!(f.tab.help_here().title, "Here: command line");
    key(&mut f.tab, KeyCode::Esc);
    // The exception filters and the tree's delete have their own tables.
    f.tab.dap_exception_picker = Some(ExceptionPicker { cursor: 0 });
    assert_eq!(f.tab.help_here().title, "Here: exception filters");
    f.tab.dap_exception_picker = None;
    f.tab.tree_prompt = Some((pass2::TreePrompt::Delete(p.clone()), String::new()));
    assert_eq!(f.tab.help_here().title, "Here: file tree delete");
    f.tab.tree_prompt = Some((pass2::TreePrompt::Rename(p.clone()), String::new()));
    assert_eq!(f.tab.help_here().title, "Here: file tree prompt");
    f.tab.tree_prompt = None;
    assert_eq!(f.tab.help_here().title, "Here: normal mode");
    let _ = fs::remove_dir_all(&f.dir);
}

/// The insert-mode table says what Tab and Enter do: Tab walks the
/// completion list (its own table), Enter accepts there.
#[test]
fn the_completion_list_has_its_own_table() {
    let rows = crate::help::COMPLETION.keys;
    assert!(rows.iter().any(|(k, _, d)| *k == "Enter" && d.contains("Insert the selected")));
    assert!(rows.iter().any(|(k, _, d)| k.starts_with("Tab") && d.contains("next item")));
    assert!(!crate::help::INSERT.keys.iter().any(|(_, _, d)| d.contains("Accept")));
}
