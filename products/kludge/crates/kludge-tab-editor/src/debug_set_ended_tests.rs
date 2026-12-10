//! Debug sets, 8.15: the entry file, the waiting view with nothing open,
//! and the launcher's word that an app ended (`kludge debug --set <s>
//! --ended <app> [--reason ...]`, handed over through the server's
//! [`DebugSetBoard`]). A child of `roots_tests`, for its in-process
//! `DapFake` (no python3). The tests wait on what the editor shows or the
//! fake received, never on the clock (60 s is a hang catcher); the set's
//! clock is injected.
use super::*;
use debug_set::{DebugSetBoard, EndedNote};

/// The screen at 120x40, one string per row.
fn screen(tab: &mut EditorTab) -> Vec<String> {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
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

/// `arg` with an entry file.
fn with_entry(dir: &Path, app: &str, port: u16, entry: &Path) -> DebugAppArg {
    DebugAppArg {
        entry: Some(entry.display().to_string()),
        ..arg(dir, app, port)
    }
}

/// The front app's entry file opens in the editor, through the same
/// `open_or_focus` as `:e` (so with its grammar: spans after a frame),
/// the keys on it, the debug panel up in its waiting state.
#[test]
fn an_entry_file_opens_coloured_with_the_panel_waiting() {
    let mut fx = fixture("entry");
    let dir = fx.dir.clone();
    let port = closed_port();
    let entry = dir.join("api/app.py");
    open_set(
        &mut fx.tab,
        "demo",
        vec![
            with_entry(&dir, "api", port, &entry),
            arg(&dir, "web", port),
        ],
    );
    assert_eq!(
        status(&fx.tab),
        "debug set demo: app.py open - F9 (<leader> d b) sets a breakpoint on the cursor \
         line; <leader> w 1..2 switches apps"
    );
    assert_eq!(active_path_row(&fx.tab).map(|p| p.0), Some(entry.clone()));
    assert!(!fx.tab.explorer_focused, "the keys are on the file");
    assert!(fx.tab.dap_panel_open);
    wait(&mut fx.tab, "waiting", |t| {
        header(t).starts_with("1 api [waiting]")
    });
    let rows = screen(&mut fx.tab);
    assert!(
        fx.tab.active_buffer().unwrap().syntax_span_rows() > 0,
        "the file has its grammar's colours"
    );
    assert!(
        shows(
            &rows,
            &format!("debug | waiting for api to listen on 127.0.0.1:{port}")
        ),
        "{rows:#?}"
    );
    assert!(!shows(&rows, "no buffer open"), "{rows:#?}");
    // The same file opened by `:e` in a plain editor gets the same spans.
    let mut plain = tab_over(&fx.rt, fx.kv.clone(), &dir);
    plain.handle_command(&format!(":e {}", entry.display()));
    let _ = screen(&mut plain);
    assert_eq!(
        plain.active_buffer().unwrap().syntax_span_rows(),
        fx.tab.active_buffer().unwrap().syntax_span_rows()
    );
}

/// A named entry file that is not there: the set opens anyway, the
/// explorer at the root, and the status line names the file.
#[test]
fn a_missing_entry_file_is_named_and_the_set_still_opens() {
    let mut fx = fixture("entry-missing");
    let dir = fx.dir.clone();
    let gone = dir.join("api/nope.py");
    open_set(
        &mut fx.tab,
        "demo",
        vec![with_entry(&dir, "api", closed_port(), &gone)],
    );
    assert!(fx.tab.layout.is_none());
    assert!(fx.tab.explorer.is_some());
    assert_eq!(
        status(&fx.tab),
        format!(
            "debug set demo: entry file {} not found - {}",
            gone.display(),
            debug_set::OPEN_A_FILE
        )
    );
}

/// No entry known: the explorer at the app's root, the debug panel in
/// its waiting state (never the gray `no buffer open` page) and one line
/// naming the real keys.
#[test]
fn with_no_entry_the_explorer_the_panel_and_the_hint_show() {
    let mut fx = fixture("no-entry");
    let dir = fx.dir.clone();
    let port = closed_port();
    open_set(&mut fx.tab, "demo", vec![arg(&dir, "api", port)]);
    assert_eq!(
        status(&fx.tab),
        "debug set demo: open a file (l / Enter in the explorer, or :e <path>), then F9 \
         (<leader> d b) sets a breakpoint on the cursor line"
    );
    assert!(fx.tab.layout.is_none() && fx.tab.explorer.is_some());
    wait(&mut fx.tab, "waiting", |t| header(t) == "1 api [waiting]");
    let rows = screen(&mut fx.tab);
    for want in [
        "1 api [waiting]",
        "debug set demo: api",
        "no file open",
        "debug | waiting for api to listen",
    ] {
        assert!(shows(&rows, want), "{want}: {rows:#?}");
    }
    assert!(!shows(&rows, "no buffer open"), "{rows:#?}");
    // The explorer has the keys (`l` / Enter opens a file).
    assert!(fx.tab.explorer_focused);
}

/// The three states on the header, the panel and the status line:
/// waiting (nothing listens), attached, ended with the launcher's reason.
/// Once ended nothing attaches again by itself - not when the port
/// listens again, not when the retry would have come - until `<leader> d
/// d` twice.
#[test]
fn waiting_attached_then_ended_with_its_reason_and_no_retry() {
    let mut fx = fixture("ended");
    let dir = fx.dir.clone();
    let api = DapFake::start();
    api.restart_down();
    let board = Arc::new(DebugSetBoard::default());
    fx.tab.ctx.set_session_id(7);
    fx.tab.set_debug_board(board.clone());
    open_set(&mut fx.tab, "demo", vec![arg(&dir, "api", api.port)]);
    wait(&mut fx.tab, "waiting", |t| header(t) == "1 api [waiting]");
    assert_eq!(
        fx.tab.debug_set_front_note().as_deref(),
        Some(format!("waiting for api to listen on 127.0.0.1:{}", api.port).as_str())
    );
    assert!(board.holds("demo"), "published from poll");

    // The program listens: the next retry attaches (the clock moves on
    // each poll - a frozen one raced a late `ConnectFailed`).
    api.restart_up();
    wait_ticking(&mut fx.tab, "attached", |t| link(t, 0) == Link::Attached);
    attach_all(&mut fx.tab, &[&api]);
    assert_eq!(header(&fx.tab), "1 api [attached]");
    assert_eq!(fx.tab.debug_set_front_note(), None);
    let attaches = api.count("attach");

    // The program dies; the launcher says why, on stdin, through the
    // server: one line, cut for the header.
    api.restart_down();
    let told = board
        .deliver(
            "demo",
            &EndedNote {
                app: "api".into(),
                reason: Some("api: exited 1\nOSError: [Errno 48] Address already in use\n".into()),
            },
        )
        .unwrap();
    assert_eq!(told, vec![7]);
    wait(&mut fx.tab, "ended", |t| link(t, 0) != Link::Attached);
    let why = "api: exited 1 OSError: [Errno 48] Address already in use";
    assert_eq!(link(&fx.tab, 0), Link::Ended(Some(why.into())));
    assert_eq!(
        header(&fx.tab),
        "1 api [ended: api: exited 1 OSError: [Errno...]"
    );
    assert_eq!(
        status(&fx.tab),
        format!(
            "debug set: api ended: {why} - <leader> d d twice attaches again after a new launch"
        )
    );
    let rows = screen(&mut fx.tab);
    assert!(
        shows(&rows, "debug | api ended: api: exited 1"),
        "{rows:#?}"
    );

    // The port listens again and every retry is due: nothing attaches,
    // the state and the line stay.
    api.restart_up();
    fx.tab.debug_set.as_mut().unwrap().clock =
        Some(Instant::now() + Duration::from_secs(30 * 86_400));
    for _ in 0..50 {
        fx.tab.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(api.count("attach"), attaches, "no retry after ended");
    assert_eq!(link(&fx.tab, 0), Link::Ended(Some(why.into())));
    assert!(
        !status(&fx.tab).contains("attaching again"),
        "{}",
        status(&fx.tab)
    );

    // `<leader> d d` twice: a new launch is attached again.
    feed(&mut fx.tab, " dd");
    assert_eq!(header(&fx.tab), "1 api [off]");
    feed(&mut fx.tab, " dd");
    wait(&mut fx.tab, "attached again", |t| {
        link(t, 0) == Link::Attached
    });
    assert_eq!(header(&fx.tab), "1 api [attached]");
}

/// The board hands a note only to the sessions with that set open; a
/// background app ends without a reason; an app the set does not have is
/// refused at the board; a closed set is unpublished.
#[test]
fn the_board_tells_only_the_session_with_the_set() {
    let fx = fixture("board");
    let dir = fx.dir.clone();
    let port = closed_port();
    let board = Arc::new(DebugSetBoard::default());
    let mut a = tab_over(&fx.rt, fx.kv.clone(), &dir);
    a.ctx.set_session_id(1);
    a.set_debug_board(board.clone());
    let mut b = tab_over(&fx.rt, fx.kv.clone(), &dir);
    b.ctx.set_session_id(2);
    b.set_debug_board(board.clone());
    open_set(
        &mut a,
        "demo",
        vec![arg(&dir, "api", port), arg(&dir, "web", port)],
    );
    a.poll();
    b.poll();
    assert_eq!(
        board.deliver(
            "demo",
            &EndedNote {
                app: "worker".into(),
                reason: None
            }
        ),
        Err("debug set `demo` has no app `worker` (its apps: api, web)".into())
    );
    let told = board
        .deliver(
            "demo",
            &EndedNote {
                app: "web".into(),
                reason: None,
            },
        )
        .unwrap();
    assert_eq!(told, vec![1]);
    a.poll();
    b.poll();
    assert!(header(&a).contains("2 web [ended]"), "{}", header(&a));
    assert_eq!(
        status(&a),
        "debug set: web ended (its launcher says so) - <leader> d d twice attaches again \
         after a new launch"
    );
    assert!(b.debug_set.is_none() && !status(&b).contains("ended"));
    // The front app stays in front; a background app has no session.
    assert_eq!(front(&a), 0);
    a.debug_set_close();
    a.poll();
    assert!(!board.holds("demo"));
    assert_eq!(
        board.deliver(
            "demo",
            &EndedNote {
                app: "api".into(),
                reason: None
            }
        ),
        Err("no running session has debug set `demo` open".into())
    );
}
