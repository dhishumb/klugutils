// `RenameWindowIn` / `CloseWindowIn`: the sidebar acts on the tab row it
// highlights, which may belong to a session the window isn't attached to,
// running or only saved. Before these, a tab could only be renamed or
// closed from inside its own session.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SessionInfo, read_frame,
    write_frame,
};
use tokio::net::UnixStream;
use tokio::time::timeout;

/// A per-test state and socket dir, removed however the test ends.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A scratch plyd, killed however the test ends: a failed assertion
/// unwinds past any `kill()` written after it and leaves a daemon running.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Daemon, std::path::PathBuf) {
    let child = Daemon(
        Command::new(env!("CARGO_BIN_EXE_plyd"))
            .env("XDG_RUNTIME_DIR", tmp)
            .env("PLY_STATE_DIR", tmp)
            .env("PLY_NO_RC", "1")
            .env_remove("HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn plyd"),
    );
    let sock = tmp.join("ply/sock");
    for _ in 0..100 {
        if sock.exists() && UnixStream::connect(&sock).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(UnixStream::connect(&sock).await.is_ok(), "socket not up");
    (child, sock)
}

async fn hello(sock: &std::path::Path) -> UnixStream {
    let mut stream = UnixStream::connect(sock).await.unwrap();
    write_frame(
        &mut stream,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await
    .unwrap();
    let _ = read_frame::<_, ServerMsg>(&mut stream).await.unwrap();
    stream
}

async fn attach(sock: &std::path::Path, session: &str) -> (UnixStream, LayoutSnapshot) {
    let mut stream = hello(sock).await;
    write_frame(
        &mut stream,
        &ClientMsg::Attach {
            session: session.into(),
            cols: 100,
            rows: 30,
        },
    )
    .await
    .unwrap();
    loop {
        match read_frame::<_, ServerMsg>(&mut stream).await.unwrap() {
            ServerMsg::Attached { layout, .. } => return (stream, layout),
            ServerMsg::Error(e) => panic!("attach {session}: {e}"),
            _ => {}
        }
    }
}

/// Read past output and layout traffic until a `Layout` that satisfies `ok`.
async fn wait_layout(
    stream: &mut UnixStream,
    ok: impl Fn(&LayoutSnapshot) -> bool,
) -> LayoutSnapshot {
    loop {
        if let ServerMsg::Layout(l) = read_frame::<_, ServerMsg>(stream).await.unwrap()
            && ok(&l)
        {
            return l;
        }
    }
}

/// Send `msg` and return its answer: `Ok` for `Ack`, `Err` with the text
/// of an `Error`. Anything else the attached session streams is skipped.
async fn ask(stream: &mut UnixStream, msg: ClientMsg) -> Result<(), String> {
    write_frame(stream, &msg).await.unwrap();
    loop {
        match read_frame::<_, ServerMsg>(stream).await.unwrap() {
            ServerMsg::Ack => return Ok(()),
            ServerMsg::Error(e) => return Err(e),
            _ => {}
        }
    }
}

async fn sessions(sock: &std::path::Path) -> Vec<SessionInfo> {
    let mut stream = hello(sock).await;
    write_frame(&mut stream, &ClientMsg::ListSessions)
        .await
        .unwrap();
    match read_frame::<_, ServerMsg>(&mut stream).await.unwrap() {
        ServerMsg::Sessions(all) => all,
        other => panic!("expected Sessions, got {other:?}"),
    }
}

async fn session(sock: &std::path::Path, name: &str) -> SessionInfo {
    sessions(sock)
        .await
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no session {name}"))
}

/// What a refusal must leave alone: every session's tab names and panes.
async fn shape(sock: &std::path::Path) -> Vec<(String, Vec<(String, Vec<PaneId>)>)> {
    sessions(sock)
        .await
        .into_iter()
        .map(|s| {
            let tabs = s
                .windows
                .iter()
                .map(|w| (w.name.clone(), w.panes.iter().map(|p| p.id).collect()))
                .collect();
            (s.name, tabs)
        })
        .collect()
}

fn tab_names(s: &SessionInfo) -> Vec<String> {
    s.windows.iter().map(|w| w.name.clone()).collect()
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Open a new tab on the session `stream` is attached to and wait for it.
async fn new_tab(stream: &mut UnixStream, tabs: usize) {
    write_frame(stream, &ClientMsg::NewWindow).await.unwrap();
    wait_layout(stream, |l| l.windows.len() == tabs).await;
}

#[tokio::test]
async fn a_running_sessions_tab_from_another_session() {
    let scratch = Scratch::new("wr");
    let tmp = &scratch.0;
    let (_daemon, sock) = spawn_daemon(tmp).await;

    let res = timeout(Duration::from_secs(30), async {
        // B with two tabs, watched by a window attached to it.
        let (mut on_b, _) = attach(&sock, "b").await;
        new_tab(&mut on_b, 2).await;
        // The sender sits in A.
        let (mut on_a, _) = attach(&sock, "a").await;

        // Rename B's second tab from A.
        let r = ask(
            &mut on_a,
            ClientMsg::RenameWindowIn {
                session: "b".into(),
                index: 1,
                name: "  logs ".into(),
            },
        )
        .await;
        assert_eq!(r, Ok(()));
        assert_eq!(tab_names(&session(&sock, "b").await)[1], "logs");
        wait_layout(&mut on_b, |l| {
            l.windows.get(1).is_some_and(|w| w.name == "logs")
        })
        .await;
        // A itself is untouched.
        assert_eq!(session(&sock, "a").await.windows.len(), 1);

        // Refusals change nothing anywhere.
        let before = shape(&sock).await;
        for (msg, want) in [
            (
                ClientMsg::RenameWindowIn {
                    session: "nope".into(),
                    index: 0,
                    name: "x".into(),
                },
                "no such session",
            ),
            (
                ClientMsg::RenameWindowIn {
                    session: "b".into(),
                    index: 2,
                    name: "x".into(),
                },
                "no window 2",
            ),
            (
                ClientMsg::RenameWindowIn {
                    session: "b".into(),
                    index: 1,
                    name: "   ".into(),
                },
                "cannot be empty",
            ),
            (
                ClientMsg::CloseWindowIn {
                    session: "nope".into(),
                    index: 0,
                },
                "no such session",
            ),
            (
                ClientMsg::CloseWindowIn {
                    session: "b".into(),
                    index: 2,
                },
                "no window 2",
            ),
        ] {
            let what = format!("{msg:?}");
            let e = ask(&mut on_a, msg).await.expect_err(&what);
            assert!(e.contains(want), "{what}: {e}");
        }
        assert_eq!(shape(&sock).await, before);
        assert!(
            !sessions(&sock).await.iter().any(|s| s.name == "nope"),
            "a refusal must not create the session"
        );

        // The shell in B's second tab says who it is.
        let pane = session(&sock, "b").await.windows[1].panes[0].id;
        let pid_file = tmp.join("pid");
        let line = format!("echo $$ > {}.tmp && mv {0}.tmp {0}\n", pid_file.display());
        let mut probe = hello(&sock).await;
        let r = ask(
            &mut probe,
            ClientMsg::SendInputTo {
                session: "b".into(),
                pane: Some(pane),
                bytes: line.into_bytes(),
            },
        )
        .await;
        assert_eq!(r, Ok(()));
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        };
        assert!(alive(pid));

        // Close it from A: the tab goes, B's window hears, the shell ends.
        let r = ask(
            &mut on_a,
            ClientMsg::CloseWindowIn {
                session: "b".into(),
                index: 1,
            },
        )
        .await;
        assert_eq!(r, Ok(()));
        assert_eq!(session(&sock, "b").await.windows.len(), 1);
        wait_layout(&mut on_b, |l| l.windows.len() == 1).await;
        while alive(pid) {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        // B's last tab is refused, and B keeps it and its shell.
        let before = shape(&sock).await;
        let e = ask(
            &mut on_a,
            ClientMsg::CloseWindowIn {
                session: "b".into(),
                index: 0,
            },
        )
        .await
        .expect_err("closing the only tab");
        assert_eq!(e, "that is its only tab; delete the session instead");
        assert_eq!(shape(&sock).await, before);
    })
    .await;
    res.expect("test timed out");
}

#[tokio::test]
async fn a_saved_sessions_tab_is_edited_on_disk() {
    let scratch = Scratch::new("ws");
    let tmp = &scratch.0;
    let (first, sock) = spawn_daemon(tmp).await;

    // C with three tabs, then the daemon goes away: after a restart C is
    // only saved until someone attaches. Every layout change is persisted
    // before clients hear of it, so the third tab is on disk by now.
    let made = timeout(Duration::from_secs(20), async {
        let (mut on_c, _) = attach(&sock, "c").await;
        new_tab(&mut on_c, 2).await;
        new_tab(&mut on_c, 3).await;
    })
    .await;
    drop(first);
    made.expect("setup timed out");
    let (_daemon, sock) = spawn_daemon(tmp).await;

    let res = timeout(Duration::from_secs(30), async {
        let (mut on_a, _) = attach(&sock, "a").await;
        let c = session(&sock, "c").await;
        assert_eq!(c.windows.len(), 3);
        // A running session reports its size; a saved one reports 0.
        assert_eq!(c.cols, 0, "c should be saved, not running");

        let r = ask(
            &mut on_a,
            ClientMsg::RenameWindowIn {
                session: "c".into(),
                index: 1,
                name: "notes".into(),
            },
        )
        .await;
        assert_eq!(r, Ok(()));
        let c = session(&sock, "c").await;
        assert_eq!(tab_names(&c)[1], "notes");
        assert_eq!(c.cols, 0, "renaming must not start c");

        // Refusals change nothing.
        let before = shape(&sock).await;
        for msg in [
            ClientMsg::RenameWindowIn {
                session: "c".into(),
                index: 3,
                name: "x".into(),
            },
            ClientMsg::RenameWindowIn {
                session: "c".into(),
                index: 0,
                name: "".into(),
            },
            ClientMsg::CloseWindowIn {
                session: "c".into(),
                index: 3,
            },
        ] {
            let what = format!("{msg:?}");
            ask(&mut on_a, msg).await.expect_err(&what);
        }
        assert_eq!(shape(&sock).await, before);

        // Close the last tab, then the first: "notes" is all that's left.
        for index in [2, 0] {
            let r = ask(
                &mut on_a,
                ClientMsg::CloseWindowIn {
                    session: "c".into(),
                    index,
                },
            )
            .await;
            assert_eq!(r, Ok(()), "close tab {index} of c");
        }
        let c = session(&sock, "c").await;
        assert_eq!(tab_names(&c), ["notes"]);
        assert_eq!(c.cols, 0, "closing must not start c");

        let before = shape(&sock).await;
        let e = ask(
            &mut on_a,
            ClientMsg::CloseWindowIn {
                session: "c".into(),
                index: 0,
            },
        )
        .await
        .expect_err("closing the only tab");
        assert_eq!(e, "that is its only tab; delete the session instead");
        assert_eq!(shape(&sock).await, before);

        // And C comes up from the edited layout.
        let (_on_c, layout) = attach(&sock, "c").await;
        let names: Vec<&str> = layout.windows.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["notes"]);
    })
    .await;
    res.expect("test timed out");
}
