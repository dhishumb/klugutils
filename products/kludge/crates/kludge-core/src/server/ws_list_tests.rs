//! `<leader> w l` with two live sessions of one in-process server (8.14):
//! real session threads over socket pairs, one `Services` (store, shared
//! documents, the workspace note), keys sent as `ClientMsg::Input`, the
//! screen rebuilt from the frames each client receives. Waits are on
//! state (the note, the store, the screen); 60 s is a hang catcher only.
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_ipc::{Attach, ClientMsg, PROTOCOL_VERSION, ServerMsg, SessionId, TermCaps};

use super::{Registry, handle_connection, handle_control};
use crate::app::Services;
use crate::app::test_support::test_services;

/// One attached client: its socket, its session and its screen.
pub(super) struct Live {
    pub(super) c: UnixStream,
    pub(super) id: SessionId,
    screen: Arc<Mutex<Vec<Vec<String>>>>,
    /// The code of the `Quit` the server sent this client, once it did.
    quit: Arc<Mutex<Option<i32>>>,
}

const COLS: u16 = 100;
const ROWS: u16 = 30;

impl Live {
    pub(super) fn start(services: &Arc<Services>, registry: &Arc<Registry>, cwd: &Path) -> Self {
        let mut live = Self::connect(services, registry, cwd, Attach::New);
        live.send(ClientMsg::OpenTab {
            name: "editor".into(),
            targets: Vec::new(),
        });
        live
    }

    /// A client attached to session `id`, which has none (`--attach`).
    pub(super) fn resume(
        services: &Arc<Services>,
        registry: &Arc<Registry>,
        cwd: &Path,
        id: SessionId,
    ) -> Self {
        Self::connect(services, registry, cwd, Attach::Resume(id))
    }

    /// The client goes away as a closed terminal does; its session lives on.
    pub(super) fn leave(self) {
        let _ = self.c.shutdown(std::net::Shutdown::Both);
    }

    fn connect(
        services: &Arc<Services>,
        registry: &Arc<Registry>,
        cwd: &Path,
        attach: Attach,
    ) -> Self {
        let (server_end, mut c) = UnixStream::pair().expect("socketpair");
        let (svc, reg) = (services.clone(), registry.clone());
        let t = std::thread::spawn(move || {
            handle_connection(server_end, svc, reg, Arc::new(AtomicBool::new(false)))
        });
        kludge_ipc::write_msg(
            &mut c,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                binary_version: "test".into(),
                cwd: cwd.to_path_buf(),
                shell: "sh".into(),
                attach,
            },
        )
        .unwrap();
        let _welcome: ServerMsg = kludge_ipc::read_msg(&mut c).unwrap();
        let caps = TermCaps {
            cols: COLS,
            rows: ROWS,
            image_protocol: "halfblocks".into(),
            font_size: (0, 0),
            bracketed_paste: false,
            glyph_widths: Default::default(),
        };
        kludge_ipc::write_msg(&mut c, &ClientMsg::Caps(caps)).unwrap();
        let ServerMsg::Attached { session_id } = kludge_ipc::read_msg(&mut c).unwrap() else {
            panic!("expected Attached");
        };
        t.join().unwrap().unwrap();
        let screen = Arc::new(Mutex::new(vec![
            vec![" ".to_string(); COLS as usize];
            ROWS as usize
        ]));
        let mut reader = c.try_clone().unwrap();
        let s = screen.clone();
        let quit = Arc::new(Mutex::new(None));
        let q = quit.clone();
        std::thread::spawn(move || {
            while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut reader) {
                if let ServerMsg::Quit { code } = msg {
                    *q.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
                }
                // A full repaint follows (an attach, a switch landing, a
                // resize): blank the mirror as the client does.
                if let ServerMsg::Redraw = msg {
                    for row in s.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                        row.iter_mut().for_each(|c| *c = " ".to_string());
                    }
                }
                if let ServerMsg::Frame { cells, .. } = msg {
                    let mut g = s.lock().unwrap_or_else(|e| e.into_inner());
                    for (x, y, cell) in cells {
                        if let Some(row) = g.get_mut(y as usize)
                            && let Some(at) = row.get_mut(x as usize)
                        {
                            *at = cell.symbol;
                        }
                    }
                }
            }
        });
        Self {
            c,
            id: session_id,
            screen,
            quit,
        }
    }

    pub(super) fn send(&mut self, msg: ClientMsg) {
        kludge_ipc::write_msg(&mut self.c, &msg).unwrap();
    }

    pub(super) fn key(&mut self, code: KeyCode) {
        self.send(ClientMsg::Input(Event::Key(KeyEvent::new(
            code,
            KeyModifiers::NONE,
        ))));
    }

    pub(super) fn typed(&mut self, text: &str) {
        for ch in text.chars() {
            self.key(KeyCode::Char(ch));
        }
    }

    /// The exit code the server's `Quit` carried, once it came.
    pub(super) fn quit_code(&self) -> Option<i32> {
        *self.quit.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn text(&self) -> String {
        let g = self.screen.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().map(|r| r.concat() + "\n").collect()
    }
}

/// Wait until `done`; 60 s catches a hang, it is not the assertion.
pub(super) fn wait(what: &str, mut done: impl FnMut() -> bool, show: impl Fn() -> String) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "never saw {what}:\n{}", show());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn auto(root: &Path) -> String {
    format!(".proj{}", root.display())
}

/// Session B has workspace `x` in front (its file typed into, unsaved);
/// session A's list marks `x` with `(session <B>)`; A switches to it and
/// neither loses text; B ends and the mark goes.
#[test]
fn the_workspace_list_marks_another_live_session() {
    let services = test_services();
    let registry = Arc::new(Registry::new());
    let dir = std::fs::canonicalize(crate::search::test_dir("ws-list")).unwrap();
    // Two folders with no project marker: each its own fallback root, so
    // nothing is indexed and no git runs.
    let (da, db) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&da).unwrap();
    std::fs::create_dir_all(&db).unwrap();
    let (fa, fb): (PathBuf, PathBuf) = (da.join("a.txt"), db.join("b.txt"));
    std::fs::write(&fa, "a line\n").unwrap();
    std::fs::write(&fb, "b line\n").unwrap();
    let ws = services.open_workspaces.clone();

    // B: `x` in front, an unsaved edit in b.txt.
    let mut b = Live::start(&services, &registry, &dir);
    b.typed(&format!(":e {}", fb.display()));
    b.key(KeyCode::Enter);
    wait(
        "B in its project",
        || ws.of(b.id) == Some(auto(&db)),
        || b.text(),
    );
    b.typed(":wsave x");
    b.key(KeyCode::Enter);
    wait(
        "B on x",
        || ws.of(b.id).as_deref() == Some("x"),
        || b.text(),
    );
    b.typed("iB");
    b.key(KeyCode::Esc);
    let unsaved = || {
        services
            .docs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(&fb)
            .is_some_and(|d| d.dirty && d.text.starts_with("Bb line"))
    };
    wait("B's unsaved edit", unsaved, || b.text());

    // A: its own project, then the list.
    let mut a = Live::start(&services, &registry, &dir);
    a.typed(&format!(":e {}", fa.display()));
    a.key(KeyCode::Enter);
    wait(
        "A in its project",
        || ws.of(a.id) == Some(auto(&da)),
        || a.text(),
    );
    a.typed(" wl");
    let marked = format!("x  1 buffer  (session {})", b.id);
    wait(
        "x marked in A's list",
        || a.text().contains(&marked),
        || a.text(),
    );
    assert!(a.text().contains(" workspaces ("), "{}", a.text());

    // A switches to x: allowed; B's unsaved text is what A sees.
    a.key(KeyCode::End);
    a.key(KeyCode::Enter);
    wait(
        "A on x's project",
        || ws.of(a.id) == Some(auto(&db)),
        || a.text(),
    );
    wait(
        "A shows B's edit",
        || a.text().contains("Bb line"),
        || a.text(),
    );
    assert!(unsaved(), "the unsaved edit is still in the shared text");
    assert_eq!(ws.of(b.id).as_deref(), Some("x"), "B still has x in front");

    // B ends: its note goes, and A's next list has no mark.
    handle_control(ClientMsg::EndSession { id: b.id }, &services, &registry);
    wait("B's note gone", || ws.of(b.id).is_none(), || a.text());
    a.typed(" wl");
    wait(
        "x unmarked in A's list",
        || {
            let t = a.text();
            t.lines().any(|l| l.contains("x  1 buffer")) && !t.contains("(session ")
        },
        || a.text(),
    );
    handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
    wait("A's note gone", || ws.of(a.id).is_none(), || String::new());
    let _ = std::fs::remove_dir_all(&dir);
}
