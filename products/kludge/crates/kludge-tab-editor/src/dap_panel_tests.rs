//! The debug panel: the Output pane as a read-only viewer over the
//! trace (the console view and the protocol view), the columns by width,
//! the height keys, what a launch and the `?` Here section say about it,
//! hiding it giving the keys back.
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
    tab.dap_output = dap_log_pane(JsonDoc::empty("log"));
    tab.dap_console = dap_log_pane(JsonDoc::empty("log"));
    tab.dap_console_rows.clear();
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

fn status(tab: &EditorTab) -> String {
    tab.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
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

    /// Line `i` of the view in front.
    fn doc_line(&self, i: usize) -> String {
        self.tab.dap_view_pane().doc.line(i).to_string()
    }

    fn cursor(&self) -> usize {
        self.tab.dap_view_pane().view.cursor
    }

    fn lines(&self) -> usize {
        self.tab.dap_view_pane().doc.lines()
    }
}

/// `V j y` copies two console lines, `i` is inert, `/` finds, `G`
/// resumes following after `k` stopped it; `t` and the protocol view
/// answer the same keys over the raw trace.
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
        top.contains("debug | idle | console | f zoom | t protocol | read-only | / v y = - Tab q"),
        "{top}"
    );
    // Following: the cursor sits on the tail.
    assert_eq!(fx.lines(), 3);
    assert_eq!(fx.cursor(), 2);
    assert_eq!(fx.doc_line(0), "-- alpha one");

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
    assert!(!fx.tab.dap_view_pane().view.selecting());
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);

    // `i` (and the other edit keys) change nothing and keep the focus.
    let before = fx.tab.dap_view_pane().doc.text.clone();
    feed(&mut fx.tab, "iaoxp");
    assert_eq!(fx.tab.dap_view_pane().doc.text, before);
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
    assert_eq!(fx.lines(), 4);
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
    // `t`: the protocol view - the raw lines, its own cursor (following
    // the tail), the same keys; `t` again: back.
    feed(&mut fx.tab, "t");
    assert_eq!(fx.tab.dap_view, DapView::Protocol);
    let rows = screen_at(&mut fx.tab, 200, 40);
    let top = &rows[panel_top(&rows)];
    assert!(
        top.contains("| protocol | f zoom | t console | read-only"),
        "{top}"
    );
    assert!(
        fx.doc_line(0).ends_with("!! note    alpha one"),
        "{}",
        fx.doc_line(0)
    );
    assert_eq!(fx.cursor(), 4);
    feed(&mut fx.tab, "ggVjy");
    assert!(fx.tab.registers.get(None).contains("] !! note    beta two"));
    feed(&mut fx.tab, "t");
    assert_eq!(fx.tab.dap_view, DapView::Console);
    assert!(
        fx.tab.dap_view_pane().view.search.is_some(),
        "the console's own search"
    );
    press(&mut fx.tab, KeyCode::Esc);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    assert!(fx.tab.dap_view_pane().view.search.is_none());
    press(&mut fx.tab, KeyCode::Esc);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
}

/// The console shows what the program printed as it printed it (no
/// stamps, no protocol), kludge's notes led by `--`, the REPL plain;
/// stderr in red; a long line wraps and `End` reaches its end on screen.
#[test]
fn the_console_shows_the_programs_output() {
    let mut fx = fixture("console");
    let t = fx.dap.trace();
    t.log_output(
        "stdout",
        "INFO:     Uvicorn running on http://127.0.0.1:8000\n",
    );
    t.log_output("stderr", "Traceback (most recent call last):\n");
    t.log_note("launched api (app.py)");
    t.log_note("> x");
    t.log_value("42");
    t.log_error("exception: boom");
    t.log_output("telemetry", "{\"event\": \"x\"}\n");
    assert!(fx.tab.poll());
    let pane = &fx.tab.dap_console;
    let lines: Vec<&str> = (0..pane.doc.lines()).map(|i| pane.doc.line(i)).collect();
    assert_eq!(
        lines,
        [
            "INFO:     Uvicorn running on http://127.0.0.1:8000",
            "Traceback (most recent call last):",
            "-- launched api (app.py)",
            "> x",
            "42",
            "!! exception: boom",
        ]
    );
    assert_eq!(fx.tab.dap_console_rows.len(), lines.len());
    assert_eq!(
        fx.tab.dap_output.doc.lines(),
        7,
        "the protocol view has every line"
    );
    // Colours: stderr red, the note dim.
    fx.tab.dap_panel_open = true;
    let mut term = Terminal::new(TestBackend::new(200, 40)).unwrap();
    term.draw(|f| fx.tab.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    let find = |needle: &str| {
        (0..buf.area.height)
            .find_map(|y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                row.find(needle).map(|x| (x as u16, y))
            })
            .unwrap_or_else(|| panic!("{needle} not on screen"))
    };
    let (x, y) = find("Traceback");
    assert_eq!(buf[(x, y)].fg, Color::LightRed);
    let (x, y) = find("-- launched");
    assert_eq!(buf[(x, y)].fg, Color::DarkGray);
    let (x, y) = find("INFO:");
    assert_eq!(buf[(x, y)].fg, Color::Reset);

    // A 300-column line wraps in the pane; `End` puts the cursor on its
    // last character, on screen.
    let long = format!("{}END", "x".repeat(297));
    t.log_output("stdout", &format!("{long}\n"));
    fx.tab.poll();
    feed(&mut fx.tab, " dt");
    press(&mut fx.tab, KeyCode::End);
    assert_eq!(fx.tab.dap_console.view.keys.col, 299);
    let rows = screen_at(&mut fx.tab, 120, 40);
    let wrapped = rows.iter().filter(|r| r.contains("xxxxxxxxxx")).count();
    assert!(wrapped >= 4, "{wrapped} rows:\n{}", rows.join("\n"));
    assert!(
        rows.iter().any(|r| r.contains("xEND")),
        "{}",
        rows.join("\n")
    );
    // `Home`: back to the start.
    press(&mut fx.tab, KeyCode::Home);
    assert_eq!(fx.tab.dap_console.view.keys.col, 0);
}

/// The program's colours: the doc's text is plain (search and copy see
/// plain text), the cells carry the colours - over several lines of one
/// event (`##` on both rows), `38;5;n`, a `48;2` background - and a
/// stderr line keeps its red base where the program set no colour.
#[test]
fn the_console_keeps_the_programs_colours() {
    let mut fx = fixture("colours");
    let t = fx.dap.trace();
    t.log_output(
        "stdout",
        "\x1b[1;32m##\n##\x1b[0m done\n\x1b[38;5;208mo\x1b[48;2;1;2;3mx\x1b[0m\n",
    );
    t.log_output("stderr", "\x1b[31mred\x1b[0m plain\n");
    assert!(fx.tab.poll());
    let pane = &fx.tab.dap_console;
    let lines: Vec<&str> = (0..pane.doc.lines()).map(|i| pane.doc.line(i)).collect();
    assert_eq!(lines, ["##", "## done", "ox", "red plain"]);
    assert!(!fx.tab.dap_console.doc.text.contains('\x1b'));
    assert!(!fx.tab.dap_output.doc.text.contains('\x1b'));
    assert!(fx.tab.dap_output.doc.text.contains(".. stdout  ## done"));
    assert_eq!(fx.tab.dap_console_rows.len(), 4);

    fx.tab.dap_panel_open = true;
    let mut term = Terminal::new(TestBackend::new(200, 40)).unwrap();
    term.draw(|f| fx.tab.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    let rows: Vec<String> = (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect();
    assert!(!rows.join("\n").contains('\x1b'));
    // Where a console line is drawn: its first cell, right of the
    // pane's border (the first row whose text it is).
    let at = |line: &str| {
        let needle = format!("\u{2502}{line} ");
        let y = rows
            .iter()
            .position(|r| r.contains(&needle))
            .unwrap_or_else(|| panic!("{line:?} not on screen:\n{}", rows.join("\n")));
        let x = rows[y].find(&needle).unwrap();
        (rows[y][..x].chars().count() as u16 + 1, y as u16)
    };
    let green_bold = |x: u16, y: u16| {
        let c = &buf[(x, y)];
        assert_eq!(c.fg, Color::Green, "({x}, {y})");
        assert!(c.modifier.contains(Modifier::BOLD), "({x}, {y})");
    };
    let (x, y) = at("##");
    green_bold(x, y);
    green_bold(x + 1, y);
    let (x, y) = at("## done");
    green_bold(x, y);
    green_bold(x + 1, y);
    let done = &buf[(x + 3, y)];
    assert_eq!((done.fg, done.modifier), (Color::Reset, Modifier::empty()));
    let (x, y) = at("ox");
    assert_eq!(buf[(x, y)].fg, Color::Indexed(208));
    assert_eq!(buf[(x + 1, y)].fg, Color::Indexed(208));
    assert_eq!(buf[(x + 1, y)].bg, Color::Rgb(1, 2, 3));
    assert_eq!(buf[(x, y)].bg, Color::Reset);
    let (x, y) = at("red plain");
    assert_eq!(buf[(x, y)].fg, Color::Red);
    assert_eq!(buf[(x + 4, y)].fg, Color::LightRed, "the stderr base");

    // `y y` on a coloured row copies its plain text.
    feed(&mut fx.tab, " dt");
    feed(&mut fx.tab, "gg");
    feed(&mut fx.tab, "j");
    feed(&mut fx.tab, "yy");
    assert_eq!(fx.tab.registers.get(None).trim_end(), "## done");
}

/// The manager's bookkeeping (`!! debug`) is in the protocol view and
/// not in the console; a run note is in both.
#[test]
fn housekeeping_stays_out_of_the_console() {
    let mut fx = fixture("debug-lines");
    // The manager's own start line, from before the fixture emptied the
    // panes, is a debug line.
    let first = fx.dap.trace().lines_since(0).lines[0].clone();
    assert!(
        first.contains("] !! debug   kludge-dap manager init"),
        "{first}"
    );
    assert_eq!(dap_console::console_line(&first), None);
    let t = fx.dap.trace();
    t.log_debug("initialize sent, awaiting response via main loop");
    t.log_note("launched api (app.py)");
    assert!(fx.tab.poll());
    let console: Vec<&str> = (0..fx.tab.dap_console.doc.lines())
        .map(|i| fx.tab.dap_console.doc.line(i))
        .collect();
    assert_eq!(console, ["-- launched api (app.py)"]);
    let protocol = &fx.tab.dap_output.doc.text;
    assert!(
        protocol.contains("!! debug   initialize sent"),
        "{protocol}"
    );
    assert!(protocol.contains("!! note    launched api"), "{protocol}");
    // Coloured like a note in the protocol view.
    let line = fx.tab.dap_output.doc.line(0).to_string();
    let segs = dap_trace_segs(&line);
    assert_eq!(segs.last().unwrap().2.fg, Some(Color::LightMagenta));
}

/// More lines than the ring holds between two polls: the views are
/// rebuilt from the ring and go to the tail.
#[test]
fn a_burst_past_the_ring_rebuilds_the_output() {
    let mut fx = fixture("burst");
    fx.log("first");
    for i in 0..4100 {
        fx.dap.trace().log_note(&format!("burst {i}"));
    }
    assert!(fx.tab.poll());
    let n = fx.lines();
    assert!(n <= 4000, "the ring's lines, not every line: {n}");
    assert!(!fx.tab.dap_console.doc.text.contains("first"));
    assert!(!fx.tab.dap_output.doc.text.contains("first"));
    assert_eq!(fx.doc_line(n - 1), "-- burst 4099");
    assert_eq!(fx.cursor(), n - 1);
    assert_eq!(fx.tab.dap_console_rows.len(), n);
}

/// Past 5000 console lines the oldest go (to 4000), the kinds with them.
/// A program's banner: block and box glyphs reach the console as they
/// are (the attach probe normalizes them per terminal, not the pane), a
/// coloured line's text is plain (its colour is in the cells), a progress bar's carriage returns
/// leave its last state; the status line shows the banner's last line.
#[test]
fn the_console_shows_a_banner() {
    let mut fx = fixture("banner");
    let t = fx.dap.trace();
    t.log_output(
        "stdout",
        "\u{2588}\u{2580}\u{2588} \u{2554}\u{2550}\u{2557}\n\u{2588}\u{2584}\u{2588} \u{255a}\u{2550}\u{255d}\n\x1b[1;32m  READY\x1b[0m\n",
    );
    t.log_output("stderr", " 10%\r 50%\r100%\n");
    assert!(fx.tab.poll());
    let pane = &fx.tab.dap_console;
    let lines: Vec<&str> = (0..pane.doc.lines()).map(|i| pane.doc.line(i)).collect();
    assert_eq!(
        lines,
        [
            "\u{2588}\u{2580}\u{2588} \u{2554}\u{2550}\u{2557}",
            "\u{2588}\u{2584}\u{2588} \u{255a}\u{2550}\u{255d}",
            "  READY",
            "100%",
        ]
    );
    fx.tab.dap_panel_open = true;
    let screen = screen_at(&mut fx.tab, 120, 40);
    assert!(
        screen
            .iter()
            .any(|row| row.contains("\u{2588}\u{2580}\u{2588} \u{2554}\u{2550}\u{2557}")),
        "{}",
        screen.join("\n")
    );
    assert!(screen.iter().any(|row| row.contains("  READY")));
    assert!(!screen.join("\n").contains('\x1b'));
    // The status line: the banner's last line, escapes dropped.
    fx.tab.apply_dap_event(DapEvent::Output {
        category: "stdout".into(),
        text: "\u{2588}\n\x1b[1;32m  READY\x1b[0m\n\n".into(),
    });
    assert_eq!(
        fx.tab.status.as_ref().map(|s| s.0.as_str()),
        Some("[stdout]   READY")
    );
}

#[test]
fn the_console_trims_its_oldest_lines() {
    let mut fx = fixture("trim");
    for chunk in 0..6 {
        for i in 0..1000 {
            fx.dap
                .trace()
                .log_output("stdout", &format!("line {}\n", chunk * 1000 + i));
        }
        fx.tab.poll();
    }
    let n = fx.tab.dap_console.doc.lines();
    assert!((4000..=5000).contains(&n), "{n}");
    assert_eq!(fx.tab.dap_console_rows.len(), n);
    assert_eq!(fx.tab.dap_console.doc.line(n - 1), "line 5999");
    assert!(fx.tab.dap_output.doc.lines() <= DAP_OUTPUT_MAX_LINES);
}

/// Hiding the panel gives the keys back: focus the Output pane, hide
/// it, and `/` is the buffer's search, not the pane's. (`<leader> d p`
/// was a second route; since 8.19 it picks a project to debug.)
#[test]
fn hiding_the_panel_drops_its_focus() {
    let mut fx = fixture("hide");
    fx.log("hello");
    fx.tab.dap_panel_open = true;
    let mode = |fx: &Fx| fx.tab.active_buffer().map(|b| b.editor.mode);
    for hide in [" o"] {
        feed(&mut fx.tab, " dt");
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output, "{hide}");
        feed(&mut fx.tab, hide);
        assert!(!fx.tab.dap_panel_open, "{hide}");
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None, "{hide}");
        feed(&mut fx.tab, "/");
        assert_eq!(mode(&fx), Some(edtui::EditorMode::Search), "{hide}");
        assert!(fx.tab.dap_view_pane().view.input.is_none());
        press(&mut fx.tab, KeyCode::Esc);
        // Opening it again does not focus it.
        feed(&mut fx.tab, " o");
        assert!(fx.tab.dap_panel_open);
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
    }
    // Hidden some other way (a host flag): the next key is the buffer's.
    feed(&mut fx.tab, " dt");
    fx.tab.dap_panel_open = false;
    feed(&mut fx.tab, "/");
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
    assert_eq!(mode(&fx), Some(edtui::EditorMode::Search));
    let rows = screen_at(&mut fx.tab, 120, 40);
    assert!(rows.iter().any(|r| r.contains('/')), "the modeline shows /");
}

/// Zoom does something on every press. `<leader> d z` with no pane
/// focused focuses the Output pane and zooms it (it used to say "focus a
/// pane first"); the pane then fills the body - the buffer bar and the
/// buffers go - at 120 columns and under 80, where the one pane shown
/// was only the panel's height. A second press restores; `f` zooms from
/// the Output pane, `z` from another, each saying what it did.
#[test]
fn zoom_works_from_anywhere_and_a_second_press_restores() {
    let mut fx = fixture("zoom");
    fx.log("hello");
    fx.tab.dap_panel_open = true;
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
    for width in [120u16, 70] {
        let rows = screen_at(&mut fx.tab, width, 40);
        assert_eq!(panel_top(&rows), 39 - 14, "{width}: the panel's 14 rows");

        feed(&mut fx.tab, " dz");
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
        assert!(fx.tab.dap_pane_max);
        assert_eq!(
            status(&fx.tab),
            "debug panel: Output fills the body - f (or <leader> d z) again restores"
        );
        let rows = screen_at(&mut fx.tab, width, 40);
        assert_eq!(panel_top(&rows), 0, "{width}: the whole body: {rows:#?}");
        assert!(rows[panel_top(&rows)].contains("f zoom"), "{width}");

        feed(&mut fx.tab, " dz");
        assert!(!fx.tab.dap_pane_max);
        assert_eq!(status(&fx.tab), "debug panel: zoom off");
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output, "still focused");
        let rows = screen_at(&mut fx.tab, width, 40);
        assert_eq!(panel_top(&rows), 39 - 14, "{width}: restored");

        // `f` in the Output pane (its `z` is the viewer's `zz` / `za`).
        feed(&mut fx.tab, "f");
        assert!(fx.tab.dap_pane_max);
        feed(&mut fx.tab, "f");
        assert!(!fx.tab.dap_pane_max);
        // `z` in another pane.
        press(&mut fx.tab, KeyCode::Tab);
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Stack);
        feed(&mut fx.tab, "z");
        assert!(fx.tab.dap_pane_max);
        assert_eq!(
            status(&fx.tab),
            "debug panel: Stack fills the body - f (or <leader> d z) again restores"
        );
        let rows = screen_at(&mut fx.tab, width, 40);
        assert!(rows[0].contains("Stack (0)"), "{width}: {rows:#?}");
        feed(&mut fx.tab, "z");
        assert!(!fx.tab.dap_pane_max);
        // Leaving the panel unzooms and unfocuses it.
        press(&mut fx.tab, KeyCode::Esc);
        assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::None);
    }
}

/// The focused title reads at 80 columns: the state short, the view,
/// `f zoom` and `t`; the mode and the key list need 70 columns of pane.
#[test]
fn the_title_reads_in_a_narrow_pane() {
    let mut fx = fixture("narrow");
    fx.log("hello");
    fx.tab.dap_panel_open = true;
    feed(&mut fx.tab, " dt");
    let rows = screen_at(&mut fx.tab, 80, 40);
    let top = &rows[panel_top(&rows)];
    assert!(
        top.contains("debug | idle | console | f zoom | t protocol"),
        "{top}"
    );
    assert!(!top.contains("/ v y"), "{top}");
    assert_eq!(
        fx.tab.dap_panel_title_at(true, 48),
        "debug | idle | console | f zoom | t protocol"
    );
    let rows = screen_at(&mut fx.tab, 200, 40);
    assert!(rows[panel_top(&rows)].contains("| / v y = - Tab q"));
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
        "<leader> d t focuses the console",
        "/ search",
        "v y copy",
        "End",
        "t protocol trace",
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
        "t",
        "Home / End",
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
        fx.lines()
    );
    assert_eq!(fx.cursor(), fx.lines() - 1);

    // 5.0.1: the program's output (a `.. stdout` line and its `<<`
    // protocol line per output event, as an adapter session logs them),
    // 8000 events - past both views' trims - with each view in front;
    // and a 300-column line in every tenth event (wrapped rows).
    // 5.0.2: the same with every line coloured (`ESC[32m..ESC[0m`).
    for (view, sgr) in [
        (DapView::Console, false),
        (DapView::Protocol, false),
        (DapView::Console, true),
        (DapView::Protocol, true),
    ] {
        let mut fx = fixture("probe-view");
        fx.tab.dap_panel_open = true;
        feed(&mut fx.tab, " dt");
        fx.tab.dap_view = view;
        let long = "y".repeat(300);
        let n = 8000u32;
        let t0 = std::time::Instant::now();
        for i in 0..n {
            let text = if i % 10 == 0 {
                format!("{i} {long}")
            } else {
                format!("{i} INFO:     127.0.0.1:5000 - \"GET /items HTTP/1.1\" 200 OK")
            };
            let out = if sgr {
                format!("\x1b[32m{text}\x1b[0m\n")
            } else {
                format!("{text}\n")
            };
            fx.dap.trace().log_note(&format!("{i} {body}"));
            fx.dap.trace().log_output("stdout", &out);
            assert!(fx.tab.poll());
            term.draw(|f| fx.tab.render(f, f.area())).unwrap();
        }
        let per = t0.elapsed() / n;
        println!(
            "debug output, {view:?} in front{}: {n} output events (2 trace lines each), poll + render at 200x40: {per:?} per event (console {} lines, protocol {} lines kept)",
            if sgr { ", every line coloured" } else { "" },
            fx.tab.dap_console.doc.lines(),
            fx.tab.dap_output.doc.lines()
        );
        assert!(!fx.tab.dap_console.doc.text.contains('\x1b'));
        assert_eq!(
            fx.tab.dap_console_rows.iter().any(|r| !r.segs.is_empty()),
            sgr
        );
        assert_eq!(fx.cursor(), fx.lines() - 1);
        assert!(fx.tab.dap_console.doc.lines() <= dap_console::DAP_CONSOLE_MAX_LINES);
    }
}
