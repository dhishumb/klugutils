//! A debug set's console and view: the attach asks debugpy for the
//! program's output (`redirectOutput`), each app's output lands in its own
//! console (the front one's on screen, a switch shows the other's
//! history), and with no file open the panel is the view - zoom fills the
//! whole body. A child of `roots_tests`, for its in-process `DapFake` (no
//! python3). The tests wait on what the editor shows or the fake
//! received, never on the clock (60 s is a hang catcher).
use super::*;

/// The screen at `w`x`h`, one string per row.
fn screen_at(tab: &mut EditorTab, w: u16, h: u16) -> Vec<String> {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    let buf = term
        .draw(|f| tab.render(f, f.area()))
        .unwrap()
        .buffer
        .clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

fn shows(rows: &[String], what: &str) -> bool {
    rows.iter().any(|r| r.contains(what))
}

/// The console's text (what the Output pane shows).
fn console(tab: &EditorTab) -> String {
    tab.dap_console.doc.text.clone()
}

/// The rows the pane titled `title` spans: its top border to its bottom.
fn pane_rows(rows: &[String], title: &str) -> usize {
    let top = rows
        .iter()
        .position(|r| r.contains(title))
        .unwrap_or_else(|| {
            panic!("no pane {title}: {rows:#?}");
        });
    // In cells (chars), not bytes: the borders are multi-byte.
    let at = rows[top].find(title).unwrap();
    let col = rows[top][..at].chars().count();
    // The bottom border under the title's column.
    let bottom = (top + 1..rows.len())
        .find(|&y| rows[y].chars().nth(col) == Some('\u{2500}'))
        .unwrap_or(rows.len());
    bottom + 1 - top
}

/// Both apps are attached with `redirectOutput: true` (debugpy sends
/// none of the program's output without it). The front app's prints and
/// stderr land in the console and stay off the status line (a server's
/// log stream would bury every message there); the other app's stay in
/// its own console, which a switch shows with its history - and back.
#[test]
fn the_attach_asks_for_the_output_and_each_apps_console_keeps_its_own() {
    let mut fx = fixture("set-output");
    let dir = fx.dir.clone();
    let (api, web) = (DapFake::start(), DapFake::start());
    open_set(
        &mut fx.tab,
        "demo",
        vec![arg(&dir, "api", api.port), arg(&dir, "web", web.port)],
    );
    attach_all(&mut fx.tab, &[&api, &web]);
    for (name, fake) in [("api", &api), ("web", &web)] {
        let args = fake.last_attach().expect("an attach");
        assert_eq!(args["redirectOutput"], true, "{name}: {args}");
        assert_eq!(args["connect"]["port"], fake.port, "{name}: {args}");
    }

    let before = status(&fx.tab);
    api.output("stdout", "api print 1\n");
    api.output("stderr", "api warning 1\n");
    web.output("stdout", "web print 1\n");
    wait(&mut fx.tab, "api's lines in the console", |t| {
        console(t).contains("api print 1") && console(t).contains("api warning 1")
    });
    assert!(
        !console(&fx.tab).contains("web print 1"),
        "{}",
        console(&fx.tab)
    );
    assert_eq!(
        status(&fx.tab),
        before,
        "the program's output is not a status"
    );
    let rows = screen_at(&mut fx.tab, 120, 40);
    assert!(
        shows(&rows, "api console"),
        "the title names whose: {rows:#?}"
    );
    assert!(shows(&rows, "api print 1"), "{rows:#?}");

    // web in front: its history, not an empty console, and not api's.
    feed(&mut fx.tab, " w2");
    assert_eq!(front(&fx.tab), 1);
    wait(&mut fx.tab, "web's history", |t| {
        console(t).contains("web print 1")
    });
    assert!(
        !console(&fx.tab).contains("api print 1"),
        "{}",
        console(&fx.tab)
    );
    let rows = screen_at(&mut fx.tab, 120, 40);
    assert!(shows(&rows, "web console"), "{rows:#?}");
    // api goes on printing in the background; back in front it is all there.
    api.output("stdout", "api print 2\n");
    feed(&mut fx.tab, " w1");
    wait(&mut fx.tab, "api's history", |t| {
        console(t).contains("api print 1") && console(t).contains("api print 2")
    });
    assert!(
        !console(&fx.tab).contains("web print 1"),
        "{}",
        console(&fx.tab)
    );
}

/// With no file open the panel takes the body under the note; zoom
/// (`f`, `<leader> d z`) gives the pane the whole body - the note and the
/// side column go - and again brings them back, at 120 columns and under
/// 80 alike. `=` / `-` say why they change nothing here.
#[test]
fn zoom_fills_the_whole_body_in_a_set_with_no_file() {
    let mut fx = fixture("set-zoom");
    let dir = fx.dir.clone();
    open_set(&mut fx.tab, "demo", vec![arg(&dir, "api", closed_port())]);
    assert_eq!(fx.tab.dap_pane_focus, DapPaneFocus::Output);
    for width in [120u16, 70] {
        let rows = screen_at(&mut fx.tab, width, 40);
        assert!(shows(&rows, "no file open"), "{width}: {rows:#?}");
        let unzoomed = pane_rows(&rows, "api console");

        feed(&mut fx.tab, "f");
        assert!(fx.tab.dap_pane_max);
        assert_eq!(
            status(&fx.tab),
            "debug panel: Output fills the body - f (or <leader> d z) again restores"
        );
        let rows = screen_at(&mut fx.tab, width, 40);
        assert!(!shows(&rows, "no file open"), "the note goes: {rows:#?}");
        assert!(!shows(&rows, "Locals"), "the side column goes: {rows:#?}");
        let zoomed = pane_rows(&rows, "api console");
        // The header row and the status line are all it leaves.
        assert_eq!(zoomed, 40 - 2, "{width}: {rows:#?}");
        assert!(zoomed > unzoomed, "{width}: {zoomed} vs {unzoomed}");

        // `<leader> d z` again: back.
        feed(&mut fx.tab, " dz");
        assert!(!fx.tab.dap_pane_max);
        assert_eq!(status(&fx.tab), "debug panel: zoom off");
        let rows = screen_at(&mut fx.tab, width, 40);
        assert!(shows(&rows, "no file open"), "{width}: {rows:#?}");
        assert_eq!(pane_rows(&rows, "api console"), unzoomed);
    }
    feed(&mut fx.tab, "=");
    assert_eq!(
        status(&fx.tab),
        "debug panel: it fills the body until a file is open (f zooms one pane)"
    );
}
