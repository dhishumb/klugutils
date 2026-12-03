// A cold start that can't read the state key (a new build the keychain
// hasn't been told about, a locked keychain) runs with the state locked:
// nothing saved is listed or read, and a window that attaches gets one
// fresh session. That must never cost a saved session, and an unlock must
// bring them all back without a restart. Each ordering here is one where
// it could go wrong:
//
// - the window's fresh session has the name of a saved one ("main"): its
//   one tab must not be saved over the saved tabs, and they come back
//   beside it on unlock;
// - a session made while locked has its last shell exit ("work"): it
//   ends, and what is saved under its name stays, even when the unlock
//   comes inside the 3.16.1 grace that deletes an ended session's layout;
// - a rename onto a saved name is refused while locked;
// - after the unlock every saved session is listed and restores with its
//   tabs and scrollback, and the merged session is what a restart finds.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SessionInfo, SplitDir,
    StoreOp, StoreReply, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

/// A fresh per-test dir, removed when dropped (after the daemons, which
/// are declared after it).
struct Dir(std::path::PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let p = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }

    /// Where a debug plyd keeps the key for this state dir.
    fn keys(&self) -> std::path::PathBuf {
        self.0.join(".test-keystore")
    }

    fn aside(&self) -> std::path::PathBuf {
        self.0.join("keys-aside")
    }

    /// The keychain stops giving this build the key: a new binary it
    /// hasn't been told about.
    fn lock(&self) {
        std::fs::create_dir_all(self.aside()).unwrap();
        let mut moved = 0;
        for e in std::fs::read_dir(self.keys()).unwrap().flatten() {
            std::fs::rename(e.path(), self.aside().join(e.file_name())).unwrap();
            moved += 1;
        }
        assert_eq!(moved, 1, "one key for one state");
    }

    /// The user allows it.
    fn allow(&self) {
        for e in std::fs::read_dir(self.aside()).unwrap().flatten() {
            std::fs::rename(e.path(), self.keys().join(e.file_name())).unwrap();
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Daemon {
    /// SIGTERM, and wait for the exit (the clean-shutdown save runs).
    fn terminate(&mut self) {
        unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("plyd still running 10 s after SIGTERM");
    }
}

async fn spawn_daemon(dir: &Dir, grace_ms: u64) -> (Daemon, std::path::PathBuf) {
    let tmp = &dir.0;
    let daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_plyd"))
            .env("XDG_RUNTIME_DIR", tmp)
            .env("PLY_STATE_DIR", tmp)
            .env("PLY_NO_RC", "1")
            .env("SHELL", "/bin/sh")
            .env("PLYD_END_GRACE_MS", grace_ms.to_string())
            .env_remove("PLY_TEST_KEYSTORE")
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
    assert!(UnixStream::connect(&sock).await.is_ok(), "socket missing");
    (daemon, sock)
}

async fn hello(sock: &std::path::Path) -> (OwnedReadHalf, OwnedWriteHalf) {
    let stream = UnixStream::connect(sock).await.unwrap();
    let (mut r, mut w) = stream.into_split();
    write_frame(
        &mut w,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await
    .unwrap();
    let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
    (r, w)
}

async fn attach(
    sock: &std::path::Path,
    name: &str,
) -> (OwnedReadHalf, OwnedWriteHalf, LayoutSnapshot) {
    let (mut r, mut w) = hello(sock).await;
    write_frame(
        &mut w,
        &ClientMsg::Attach {
            session: name.into(),
            cols: 80,
            rows: 24,
        },
    )
    .await
    .unwrap();
    let layout = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => layout,
        other => panic!("expected Attached, got {other:?}"),
    };
    (r, w, layout)
}

/// One request on a connection of its own, and its reply.
async fn ask(sock: &std::path::Path, msg: ClientMsg) -> ServerMsg {
    let (mut r, mut w) = hello(sock).await;
    write_frame(&mut w, &msg).await.unwrap();
    read_frame::<_, ServerMsg>(&mut r).await.unwrap()
}

async fn state(sock: &std::path::Path) -> String {
    match ask(sock, ClientMsg::Store(StoreOp::Status)).await {
        ServerMsg::Store(StoreReply::Status(s)) => s.state,
        other => panic!("expected a status, got {other:?}"),
    }
}

async fn sessions(sock: &std::path::Path) -> Vec<SessionInfo> {
    match ask(sock, ClientMsg::ListSessions).await {
        ServerMsg::Sessions(list) => list,
        other => panic!("expected Sessions, got {other:?}"),
    }
}

async fn names(sock: &std::path::Path) -> Vec<String> {
    sessions(sock).await.into_iter().map(|s| s.name).collect()
}

/// Frames read until one satisfies `stop` (returned last) or `within`
/// passes (`None` in its place).
async fn read_until(
    r: &mut OwnedReadHalf,
    within: Duration,
    stop: impl Fn(&ServerMsg) -> bool,
) -> (Vec<ServerMsg>, Option<ServerMsg>) {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        match timeout(Duration::from_millis(100), read_frame::<_, ServerMsg>(r)).await {
            Ok(Ok(msg)) if stop(&msg) => return (seen, Some(msg)),
            Ok(Ok(msg)) => seen.push(msg),
            Ok(Err(e)) => panic!("connection lost: {e}"),
            Err(_) => {}
        }
    }
    (seen, None)
}

async fn type_line(w: &mut OwnedWriteHalf, pane: PaneId, line: &str) {
    write_frame(
        w,
        &ClientMsg::SendInput {
            pane,
            bytes: format!("{line}\n").into_bytes(),
        },
    )
    .await
    .unwrap();
}

fn leaves(t: &ply_protocol::TreeNode) -> usize {
    match t {
        ply_protocol::TreeNode::Leaf(_) => 1,
        ply_protocol::TreeNode::Split { a, b, .. } => leaves(a) + leaves(b),
        ply_protocol::TreeNode::Stack { panes, .. } => panes.len(),
    }
}

fn pane_count(l: &LayoutSnapshot) -> usize {
    l.windows.iter().map(|w| leaves(&w.tree)).sum()
}

/// Round 1, the state open: "main" with two tabs, a marker on screen in
/// the first; "work" split in two. Saved by a clean stop.
async fn make_saved_sessions(sock: &std::path::Path) {
    let (mut r, mut w, l) = attach(sock, "main").await;
    type_line(&mut w, l.focused, "printf 'PLY%s\\n' SAVED").await;
    let (seen, got) = read_until(&mut r, Duration::from_secs(15), |m| {
        matches!(m, ServerMsg::PaneOutput { bytes, .. }
            if String::from_utf8_lossy(bytes).contains("PLYSAVED"))
    })
    .await;
    assert!(got.is_some(), "the marker never printed: {seen:?}");
    write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
    let (_, got) = read_until(
        &mut r,
        Duration::from_secs(5),
        |m| matches!(m, ServerMsg::Layout(l) if l.windows.len() == 2),
    )
    .await;
    assert!(got.is_some(), "no second tab in main");

    let (mut r, mut w, l) = attach(sock, "work").await;
    write_frame(
        &mut w,
        &ClientMsg::SplitPane {
            from: l.focused,
            dir: SplitDir::Vertical,
            cmd: None,
            env: Vec::new(),
        },
    )
    .await
    .unwrap();
    let (_, got) = read_until(
        &mut r,
        Duration::from_secs(5),
        |m| matches!(m, ServerMsg::Layout(l) if pane_count(l) == 2),
    )
    .await;
    assert!(got.is_some(), "no split in work");
}

#[tokio::test]
async fn a_locked_start_loses_nothing_and_an_unlock_brings_every_session_back() {
    let dir = Dir::new("lck");
    // Long enough that the unlock below lands inside it.
    let grace = 1500;
    let res = timeout(Duration::from_secs(120), async {
        let (mut d1, sock) = spawn_daemon(&dir, grace).await;
        assert_eq!(state(&sock).await, "open");
        make_saved_sessions(&sock).await;
        d1.terminate();
        drop(d1);

        // The next cold start can't read the key.
        dir.lock();
        let (d2, sock) = spawn_daemon(&dir, grace).await;
        assert_eq!(state(&sock).await, "locked");
        assert!(names(&sock).await.is_empty(), "nothing can be listed");

        // The window that was on "main" comes back to it: one fresh tab.
        let (mut main_r, _main_w, main) = attach(&sock, "main").await;
        assert_eq!(main.windows.len(), 1);
        let fresh = main.focused;

        // A session made while locked whose last shell exits: it ends,
        // and the window is told...
        let (mut work_r, mut work_w, work) = attach(&sock, "work").await;
        type_line(&mut work_w, work.focused, "exit").await;
        let (seen, got) = read_until(
            &mut work_r,
            Duration::from_secs(20),
            |m| matches!(m, ServerMsg::SessionDeleted { name } if name == "work"),
        )
        .await;
        assert!(got.is_some(), "work never ended: {seen:?}");

        // A rename onto a name that may be saved: refused.
        match ask(
            &sock,
            ClientMsg::RenameSession {
                old: "main".into(),
                new: "work".into(),
            },
        )
        .await
        {
            ServerMsg::Error(e) => assert!(e.contains("locked"), "{e}"),
            other => panic!("a rename went through while locked: {other:?}"),
        }

        // ...and the user unlocks inside the grace that deletes an
        // ended session's layout.
        dir.allow();
        let line = match ask(&sock, ClientMsg::Store(StoreOp::Unlock)).await {
            ServerMsg::Store(StoreReply::Done(line)) => line,
            other => panic!("unlock failed: {other:?}"),
        };
        assert!(
            line.contains("put the saved layout back on 1 session"),
            "{line}"
        );
        assert_eq!(state(&sock).await, "open");

        // The window on "main" gets its saved tabs back beside the one
        // it had, without reattaching.
        let (seen, got) = read_until(
            &mut main_r,
            Duration::from_secs(10),
            |m| matches!(m, ServerMsg::Layout(l) if l.windows.len() == 3),
        )
        .await;
        let Some(ServerMsg::Layout(l)) = got else {
            panic!("main's saved tabs never came back: {seen:?}");
        };
        assert_eq!(l.focused, fresh, "the focus stays on the tab in use");
        // And their screens, saved scrollback and all: this window had
        // never seen those panes, and a bare prompt there reads as lost.
        let (seen, got) = read_until(&mut main_r, Duration::from_secs(10), |m| {
            matches!(m, ServerMsg::PaneReplay { bytes, .. }
                if String::from_utf8_lossy(bytes).contains("PLYSAVED"))
        })
        .await;
        assert!(
            got.is_some(),
            "the window on main never got the saved screens: {} frames",
            seen.len()
        );

        // Well past the grace: "work" is still saved, and listed.
        tokio::time::sleep(Duration::from_millis(grace * 2)).await;
        let list = sessions(&sock).await;
        let work = list
            .iter()
            .find(|s| s.name == "work")
            .unwrap_or_else(|| panic!("work was lost: {list:?}"));
        assert_eq!(work.pane_count, 2, "work's saved split: {work:?}");
        assert!(list.iter().any(|s| s.name == "main"), "{list:?}");

        // It restores as a cold start would, split and all.
        let (_r, _w, work) = attach(&sock, "work").await;
        assert_eq!(pane_count(&work), 2);

        // And a second window on "main" sees all three tabs, the saved
        // screen replayed in the first.
        let (mut r, _w, l) = attach(&sock, "main").await;
        assert_eq!(l.windows.len(), 3);
        let (seen, got) = read_until(&mut r, Duration::from_secs(10), |m| {
            matches!(m, ServerMsg::PaneReplay { bytes, .. }
                if String::from_utf8_lossy(bytes).contains("PLYSAVED"))
        })
        .await;
        assert!(
            got.is_some(),
            "main's saved screen wasn't restored: {seen:?}"
        );

        // What is saved now is the merged session: a restart finds it.
        let mut d2 = d2;
        d2.terminate();
        drop(d2);
        let (_d3, sock) = spawn_daemon(&dir, grace).await;
        assert_eq!(state(&sock).await, "open");
        let (_r, _w, l) = attach(&sock, "main").await;
        assert_eq!(l.windows.len(), 3, "the merge wasn't saved");
        let (_r, _w, l) = attach(&sock, "work").await;
        assert_eq!(pane_count(&l), 2);
    })
    .await;
    res.expect("test timed out");
}
