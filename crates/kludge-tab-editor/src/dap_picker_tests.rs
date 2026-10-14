//! The `F5` launch picker over the `debug` document and a project's
//! `.vscode/launch.json`: the rows, the `.vscode` tag, the skipped count
//! and the `?` list.
use super::*;
use ratatui::{Terminal, backend::TestBackend};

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

/// An editor over `debug_doc` (trace off: nothing written under `~`)
/// whose session cwd is a temp project holding `launch_json`.
fn fixture(name: &str, debug_doc: &str, launch_json: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-dap-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".vscode")).unwrap();
    fs::write(dir.join(".vscode/launch.json"), launch_json).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dap = DapManager::new(
        rt.handle().clone(),
        kludge_dap::DebugConfig::parse(debug_doc).unwrap(),
    );
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(Config::default()),
        kv,
        Some(Arc::new(dap)),
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    Fx { tab, dir, _rt: rt }
}

fn press(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn screen(tab: &mut EditorTab) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    term.draw(|f| tab.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

fn assert_ascii(rows: &[String]) {
    for (y, row) in rows.iter().enumerate() {
        let bad: Vec<char> = row
            .chars()
            .filter(|c| !c.is_ascii() && !('\u{2500}'..='\u{259f}').contains(c))
            .collect();
        assert!(bad.is_empty(), "row {y}: {bad:?} | {row}");
    }
}

const DOC: &str = "trace = false\n\n[[launch]]\nname = \"doc: run\"\nadapter = \"lldb-dap\"\nprogram = \"a.out\"\n";

const LAUNCH_JSON: &str = r#"{
    // VS Code's own file, comments and all
    "version": "0.2.0",
    "configurations": [
        { "name": "py: file", "type": "debugpy", "request": "launch", "program": "${file}" },
        { "name": "py: attach", "type": "debugpy", "request": "attach", "connect": { "port": 5678 } },
        { "name": "py: pick", "type": "debugpy", "request": "attach", "processId": "${command:pickProcess}" },
    ]
}"#;

#[test]
fn f5_lists_the_document_entries_then_launch_json() {
    let mut fx = fixture("both", DOC, LAUNCH_JSON);
    press(&mut fx.tab, KeyCode::F(5));
    let picker = fx.tab.dap_picker.as_ref().expect("the picker opens");
    let rows: Vec<_> = picker
        .configs
        .iter()
        .map(|c| (c.name.as_str(), c.source))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("doc: run", LaunchSource::Document),
            ("py: file", LaunchSource::VsCode),
            ("py: attach", LaunchSource::VsCode)
        ]
    );
    assert_eq!(picker.skipped.len(), 1);

    let shown = screen(&mut fx.tab);
    let text = shown.join("\n");
    let doc_row = shown
        .iter()
        .find(|r| r.contains("doc: run"))
        .expect("document row");
    let py_row = shown
        .iter()
        .find(|r| r.contains("py: file"))
        .expect("imported row");
    assert!(py_row.contains("py: file .vscode"), "{py_row}");
    // An attach row says so, before the source tag.
    let attach_row = shown
        .iter()
        .find(|r| r.contains("py: attach"))
        .expect("attach row");
    assert!(attach_row.contains("py: attach attach .vscode"), "{attach_row}");
    assert!(!py_row.contains(" attach"), "{py_row}");
    assert!(!doc_row.contains(".vscode"), "{doc_row}");
    // The adapter column stays aligned across tagged and untagged rows.
    assert_eq!(
        doc_row.find("lldb-dap"),
        py_row.find("debugpy"),
        "{doc_row}\n{py_row}"
    );
    assert!(
        text.contains("2 from .vscode/launch.json, 1 skipped (? why)"),
        "{text}"
    );
    assert_ascii(&shown);

    // `?`: the reasons in place of the list; `?` again, back.
    press(&mut fx.tab, KeyCode::Char('?'));
    let shown = screen(&mut fx.tab);
    let text = shown.join("\n");
    assert!(
        text.contains("py: pick") && text.contains("pickProcess is not supported"),
        "{text}"
    );
    assert!(!text.contains("doc: run"), "{text}");
    assert_ascii(&shown);
    press(&mut fx.tab, KeyCode::Char('?'));
    assert!(screen(&mut fx.tab).join("\n").contains("doc: run"));
    // Esc from the list closes the picker.
    press(&mut fx.tab, KeyCode::Esc);
    assert!(fx.tab.dap_picker.is_none());
}

#[test]
fn f5_with_only_launch_json_opens_the_picker() {
    let mut fx = fixture("only", "trace = false\n", LAUNCH_JSON);
    press(&mut fx.tab, KeyCode::F(5));
    let picker = fx.tab.dap_picker.as_ref().expect("the picker opens");
    assert_eq!(picker.configs.len(), 2);
    assert!(!picker.show_skipped);
    assert!(
        !matches!(fx.tab.status, Some((_, StatusKind::Error, ..))),
        "no error: {:?}",
        fx.tab.status.as_ref().map(|s| &s.0)
    );
    // Nothing anywhere: the status line says where it looked.
    let mut empty = fixture("none", "trace = false\n", "{ \"configurations\": [] }");
    fs::remove_file(empty.dir.join(".vscode/launch.json")).unwrap();
    press(&mut empty.tab, KeyCode::F(5));
    assert!(empty.tab.dap_picker.is_none());
    let (msg, ..) = empty.tab.status.clone().expect("a status line");
    assert!(msg.contains("no .vscode/launch.json under"), "{msg}");
}

/// The debug group is `<leader> d` (was `D`; kludge binds no capital
/// letters): the which-key level is titled `Space d  debug`, and `<leader>
/// d c` with no buffer open is the same launch as `F5` - the picker. A
/// shifted `D` after the leader arms nothing.
#[test]
fn debug_chord_is_lowercase_d() {
    let mut fx = fixture("leader-d", DOC, LAUNCH_JSON);
    press(&mut fx.tab, KeyCode::Char(' '));
    press(&mut fx.tab, KeyCode::Char('D'));
    assert!(
        !fx.tab.leader_d_pending,
        "<leader> D is not the debug group"
    );
    assert!(fx.tab.dap_picker.is_none());

    press(&mut fx.tab, KeyCode::Char(' '));
    press(&mut fx.tab, KeyCode::Char('d'));
    assert!(fx.tab.leader_d_pending);
    let sheet = fx.tab.which_key().expect("the debug level");
    assert_eq!(sheet.level, "leader/d");
    assert_eq!(sheet.title, "Space d  debug");
    press(&mut fx.tab, KeyCode::Char('c'));
    assert!(!fx.tab.leader_d_pending);
    let picker = fx
        .tab
        .dap_picker
        .as_ref()
        .expect("<leader> d c opens the picker");
    assert_eq!(picker.configs.len(), 3);
}
