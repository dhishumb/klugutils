//! The debug panel: the Output pane as a read-only viewer over the
//! trace, the columns by width, the height keys, what a launch and the
//! `?` Here section say about it.
use super::*;
use ratatui::{Terminal, backend::TestBackend};

struct Fx {
    tab: EditorTab,
    dap: Arc<DapManager>,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// An editor with a debugger (trace file off: nothing written under
/// `~`), a scratch buffer open and the clipboard in memory.
fn fixture_with(name: &str, debug_doc: &str, config: Config) -> Fx {
    let dir = std::env::temp_dir().join(format!("kludge-ed-panel-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dap = Arc::new(DapManager::new(
        rt.handle().clone(),
        kludge_dap::DebugConfig::parse(debug_doc).unwrap(),
    ));
    let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    let mut tab = EditorTab::new(
        Arc::new(LspManager::new(rt.handle().clone())),
        Arc::new(config),
        kv,
        Some(dap.clone()),
        SessionCtx::new(dir.clone(), "sh".into()),
        kludge_buffer::new_shared_docs(),
    );
    tab.registers = Registers::in_memory();
    tab.open_scratch_text("s", "fn main() {}\n", "rs");
    // The manager's own start note is in the trace: take it in, then
    // start the pane empty so a test counts only its own lines.
    tab.poll();
    tab.dap_output = ViewerPane::new(JsonDoc::empty("log"));
    Fx {
        tab,
        dap,
        dir,
        _rt: rt,
    }
}

fn fixture(name: &str) -> Fx {
    fixture_with(name, "trace = false\n", Config::default())
}

fn key_of(c: char) -> KeyEvent {
    if c.is_ascii_uppercase() {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
    } else {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
}

fn feed(tab: &mut EditorTab, keys: &str) {
    for c in keys.chars() {
        tab.handle_event(&Event::Key(key_of(c)));
    }
}

fn press(tab: &mut EditorTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn screen_at(tab: &mut EditorTab, w: u16, h: u16) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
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

/// The row holding the Output pane's title (the panel's top border).
fn panel_top(rows: &[String]) -> usize {
    rows.iter()
        .position(|r| r.contains("debug | "))
        .unwrap_or_else(|| panic!("no debug panel on screen:\n{}", rows.join("\n")))
}

impl Fx {
    fn log(&mut self, msg: &str) {
        self.dap.trace().log_note(msg);
        assert!(self.tab.poll(), "a new trace line asks for a redraw");
    }

    fn doc_line(&self, i: usize) -> String {
        self.tab.dap_output.doc.line(i).to_string()
    }

    fn cursor(&self) -> usize {
        self.tab.dap_output.view.cursor
    }
}

/// `V j y` copies two trace lines, `i` is inert, `/` finds, `G`
/// resumes following after `k` stopped it.
#[test]
fn the_output_pane_answers_the_viewer_vocabulary() {
    let mut fx = fixture("vocab");
    fx.log("alpha one");
    fx.log("beta two");
    fx.log("gamma three");
    fx.tab.dap_panel_open = true;
    // `<leader> d t` focuses the output.
    feed(&mut fx.tab, " dt");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    let rows = screen_at(&mut fx.tab, 200, 40);
    let top = &rows[panel_top(&rows)];
    assert!(
        top.contains("| read-only | / search | v y copy | f zoom | = - height"),
        "{top}"
    );
    // Following: the cursor sits on the tail.
    assert_eq!(fx.tab.dap_output.doc.lines(), 3);
    assert_eq!(fx.cursor(), 2);

    // `gg V j y`: the first two lines, linewise.
    feed(&mut fx.tab, "ggV");
    let rows = screen_at(&mut fx.tab, 200, 40);
    assert!(
        rows[panel_top(&rows)].contains("V-LINE read-only"),
        "{}",
        rows[panel_top(&rows)]
    );
    feed(&mut fx.tab, "jy");
    let clip = fx.tab.registers.get(None);
    assert!(
        clip.contains("alpha one") && clip.contains("beta two"),
        "{clip:?}"
    );
    assert!(!clip.contains("gamma"), "{clip:?}");
    assert!(!fx.tab.dap_output.view.selecting());
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);

    // `i` (and the other edit keys) change nothing and keep the focus.
    let before = fx.tab.dap_output.doc.text.clone();
    feed(&mut fx.tab, "iaoxp");
    assert_eq!(fx.tab.dap_output.doc.text, before);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    assert!(
        fx.tab
            .active_buffer()
            .is_some_and(|b| b.editor.mode == edtui::EditorMode::Normal)
    );

    // `/gamma` finds the third line.
    feed(&mut fx.tab, "gg/gamma");
    press(&mut fx.tab, KeyCode::Enter);
    assert_eq!(fx.cursor(), 2);
    assert!(fx.doc_line(2).ends_with("gamma three"));

    // `k` stops following: a new line lands below, the cursor stays.
    feed(&mut fx.tab, "k");
    assert_eq!(fx.cursor(), 1);
    fx.log("delta four");
    assert_eq!(fx.tab.dap_output.doc.lines(), 4);
    assert_eq!(fx.cursor(), 1, "moved up: the view stays put");

    // `G` resumes: the next line moves the cursor with it.
    feed(&mut fx.tab, "G");
    assert_eq!(fx.cursor(), 3);
    fx.log("epsilon five");
    assert_eq!(fx.cursor(), 4);
    assert!(fx.doc_line(4).ends_with("epsilon five"));

    // `Y` is the whole output; `Esc` drops the search, then leaves.
    feed(&mut fx.tab, "Y");
    assert_eq!(fx.tab.registers.get(None).lines().count(), 5);
    press(&mut fx.tab, KeyCode::Esc);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    assert!(fx.tab.dap_output.view.search.is_none());
    press(&mut fx.tab, KeyCode::Esc);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
}

/// More lines than the ring holds between two polls: the pane is rebuilt
/// from the ring and goes to the tail.
#[test]
fn a_burst_past_the_ring_rebuilds_the_output() {
    let mut fx = fixture("burst");
    fx.log("first");
    for i in 0..600 {
        fx.dap.trace().log_note(&format!("burst {i}"));
    }
    assert!(fx.tab.poll());
    let n = fx.tab.dap_output.doc.lines();
    assert!(n <= 600, "the ring's lines, not every line: {n}");
    assert!(!fx.tab.dap_output.doc.text.contains("first"));
    assert!(fx.doc_line(n - 1).ends_with("burst 599"));
    assert_eq!(fx.cursor(), n - 1);
}

/// At 200, 120 and 70 columns the panel draws four, two and one
/// bordered panes.
#[test]
fn narrow_terminals_get_fewer_columns() {
    let mut fx = fixture("cols");
    fx.log("hello");
    fx.tab.dap_panel_open = true;
    for (w, panes) in [(200u16, 4usize), (120, 2), (70, 1)] {
        let rows = screen_at(&mut fx.tab, w, 40);
        let top = &rows[panel_top(&rows)];
        assert_eq!(top.matches('\u{250c}').count(), panes, "{w} cols: {top}");
    }
    // Two columns: the side pane is Variables until another side pane
    // is focused; `Tab` walks it and the title says so.
    let rows = screen_at(&mut fx.tab, 120, 40);
    let top = &rows[panel_top(&rows)];
    assert!(
        top.contains("Locals") && !top.contains("Tab next pane"),
        "{top}"
    );
    feed(&mut fx.tab, " dt");
    let rows = screen_at(&mut fx.tab, 120, 40);
    let top = &rows[panel_top(&rows)];
    assert!(top.contains("Locals (0)  | Tab next pane"), "{top}");
    press(&mut fx.tab, KeyCode::Tab);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Stack);
    let rows = screen_at(&mut fx.tab, 120, 40);
    let top = &rows[panel_top(&rows)];
    assert!(top.contains("Stack") && !top.contains("Locals"), "{top}");
    press(&mut fx.tab, KeyCode::Tab);
    let rows = screen_at(&mut fx.tab, 120, 40);
    let top = &rows[panel_top(&rows)];
    assert!(top.contains("Locals") && !top.contains("Stack"), "{top}");
    // One column: the focused pane alone.
    let rows = screen_at(&mut fx.tab, 70, 40);
    let top = rows
        .iter()
        .find(|r| r.contains("Locals"))
        .expect("the focused Variables pane");
    assert_eq!(top.matches('\u{250c}').count(), 1);
    assert!(!rows.iter().any(|r| r.contains("debug | ")));
}

/// `=` / `-` in a focused pane grow / shrink the panel by 2 rows,
/// clamped to 6 .. body - 4; `[editor] debug_panel_height` is the start.
#[test]
fn equals_and_minus_resize_the_panel() {
    let mut fx = fixture("height");
    fx.tab.dap_panel_open = true;
    // 40 rows: the status line is row 39, so the panel's top is 39 - h.
    let height = |fx: &mut Fx| {
        let rows = screen_at(&mut fx.tab, 120, 40);
        39 - panel_top(&rows)
    };
    assert_eq!(height(&mut fx), 14, "the default");
    feed(&mut fx.tab, " dt");
    feed(&mut fx.tab, "=");
    assert_eq!(height(&mut fx), 16);
    feed(&mut fx.tab, "--");
    assert_eq!(height(&mut fx), 12);
    feed(&mut fx.tab, "-----");
    assert_eq!(height(&mut fx), 6, "never under 6");
    feed(&mut fx.tab, &"=".repeat(30));
    // Body = 40 - status = 39 rows; four stay for the buffers.
    assert_eq!(height(&mut fx), 35, "never over body - 4");
    // The other panes answer them too.
    press(&mut fx.tab, KeyCode::Tab);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Stack);
    feed(&mut fx.tab, "--");
    assert_eq!(height(&mut fx), 31);
    // Not focused: `=` / `-` are the buffer's.
    press(&mut fx.tab, KeyCode::Esc);
    feed(&mut fx.tab, "-");
    assert_eq!(height(&mut fx), 31);

    // The setting is where it starts; under 6 is 6.
    let mut cfg = Config::default();
    cfg.editor.debug_panel_height = 8;
    let mut fx = fixture_with("height-cfg", "trace = false\n", cfg.clone());
    fx.tab.dap_panel_open = true;
    assert_eq!(height(&mut fx), 8);
    cfg.editor.debug_panel_height = 3;
    fx.tab.config_changed(&Arc::new(cfg));
    assert_eq!(height(&mut fx), 6);
}

/// A launch that opens the panel says on the status line how to reach
/// and read it.
#[test]
fn launch_announces_the_panel_keys() {
    let doc = "trace = false\n\n[[launch]]\nname = \"fake\"\nadapter = \"fake\"\n\
               program = \"prog\"\nadapter_command = \"true\"\n";
    let mut fx = fixture_with("announce", doc, Config::default());
    assert!(!fx.tab.dap_panel_open);
    press(&mut fx.tab, KeyCode::F(5));
    assert!(
        fx.tab.dap_picker.is_some(),
        "{:?}",
        fx.tab.status.as_ref().map(|s| &s.0)
    );
    press(&mut fx.tab, KeyCode::Enter);
    assert!(fx.tab.dap_panel_open);
    let (msg, kind) = fx.tab.status.clone().expect("a status line");
    assert!(matches!(kind, StatusKind::Info));
    assert_eq!(msg, DAP_PANEL_ANNOUNCE);
    for part in [
        "<leader> d t focuses the output",
        "/ search",
        "v y copy",
        "f zoom",
        "= - height",
        "<leader> o hides it",
    ] {
        assert!(msg.contains(part), "{part}: {msg}");
    }
    // The unfocused title names the keys too.
    let rows = screen_at(&mut fx.tab, 200, 40);
    assert!(
        rows[panel_top(&rows)].contains("<leader> d t focus | <leader> o hide"),
        "{}",
        rows[panel_top(&rows)]
    );

    // With the panel already open a launch just says it is launching.
    let mut fx = fixture_with("announce-open", doc, Config::default());
    fx.tab.dap_panel_open = true;
    press(&mut fx.tab, KeyCode::F(5));
    press(&mut fx.tab, KeyCode::Enter);
    let (msg, _) = fx.tab.status.clone().expect("a status line");
    assert!(msg.starts_with("dap: launching fake"), "{msg}");
}

/// `?` inside the panel opens on the focused pane's keys.
#[test]
fn help_here_lists_the_debug_panel_keys() {
    let mut fx = fixture("here");
    fx.tab.dap_panel_open = true;
    assert_eq!(fx.tab.help_here().title, "Here: normal mode");
    feed(&mut fx.tab, " dt");
    let here = fx.tab.help_here();
    assert_eq!(here.title, "Here: debug output");
    let keys: Vec<&str> = here.bindings.iter().map(|(k, _)| *k).collect();
    for k in [
        "/ ? n N",
        "v / V then y",
        "yy / Y",
        "gg / G",
        "f",
        "= / -",
        "Tab",
        "Esc / q",
        "<leader> o",
    ] {
        assert!(keys.contains(&k), "{k} missing: {keys:?}");
    }
    assert!(!fx.tab.hint_row().is_empty());
    for (focus, title) in [
        (DapPaneFocus::Stack, "Here: debug call stack"),
        (DapPaneFocus::Variables, "Here: debug variables"),
        (DapPaneFocus::Watches, "Here: debug watches"),
    ] {
        fx.tab.dap_pane_focus = focus;
        let here = fx.tab.help_here();
        assert_eq!(here.title, title);
        assert!(here.bindings.iter().any(|(k, _)| *k == "= / -"), "{title}");
    }
    // The leader still works from the panel: `<leader> o` hides it and
    // gives the keys back.
    fx.tab.dap_pane_focus = DapPaneFocus::Output;
    feed(&mut fx.tab, " o");
    assert!(!fx.tab.dap_panel_open);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
    assert_eq!(fx.tab.help_here().title, "Here: normal mode");
}

/// The plan's measurement: 2000 trace lines, one per poll, the panel
/// rendered at 200x40 after each (Output focused, following the tail).
/// `cargo test --release -p kludge-tab-editor debug_output_append_and_render_cost
/// -- --ignored --nocapture`.
#[test]
#[ignore]
fn debug_output_append_and_render_cost() {
    let mut fx = fixture("probe");
    fx.tab.dap_panel_open = true;
    feed(&mut fx.tab, " dt");
    let mut term = Terminal::new(TestBackend::new(200, 40)).unwrap();
    let body = r#"<< {"seq":12,"type":"event","event":"output","body":{"category":"stdout","output":"some program output line"}}"#;
    let n = 2000u32;
    let t0 = std::time::Instant::now();
    for i in 0..n {
        fx.dap.trace().log_note(&format!("{i} {body}"));
        assert!(fx.tab.poll());
        term.draw(|f| fx.tab.render(f, f.area())).unwrap();
    }
    let per = t0.elapsed() / n;
    println!(
        "debug output: {n} lines, poll + render at 200x40: {per:?} per line ({} lines kept)",
        fx.tab.dap_output.doc.lines()
    );
    assert_eq!(fx.cursor(), fx.tab.dap_output.doc.lines() - 1);
}
