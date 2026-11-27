// The last shell of a session exiting (`exit` in its only pane) ends the
// session: plyd drops it from memory at once and tells every window on it
// (`SessionDeleted` with its name), which closes; its saved layout goes
// from disk a grace period later. Before, the dead pane stayed in the
// session's only tab: the window lost its prompt and sat there empty,
// `ply ls` went on listing the session, and attaching to it again showed
// the same dead pane.
//
// What must not end a session: the last shell of one tab while other
// tabs remain (the tab closes), and closing the only tab by hand (it is
// replaced with a fresh shell). What must not lose one: shells dying in
// the same sweep that stops plyd (a logout, a reboot), SIGTERM or SIGKILL
// alike — every session comes back on the next start.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SessionInfo, SplitDir,
    read_frame, write_frame,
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
    /// SIGTERM, as a logout or `kill` sends, and wait for the exit (the
    /// clean-shutdown save runs in between).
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

/// A plyd on `dir`'s state and socket. `grace` sets `PLYD_END_GRACE_MS`;
/// `None` runs with the real one.
async fn spawn_daemon(dir: &Dir, grace: Option<u64>) -> (Daemon, std::path::PathBuf) {
    let tmp = &dir.0;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_plyd"));
    cmd.env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
        .env("PLY_NO_RC", "1")
        .env("SHELL", "/bin/sh")
        .env_remove("HOME")
        .env_remove("PLYD_END_GRACE_MS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(ms) = grace {
        cmd.env("PLYD_END_GRACE_MS", ms.to_string());
    }
    let daemon = Daemon(cmd.spawn().expect("spawn plyd"));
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

async fn list_sessions(sock: &std::path::Path) -> Vec<SessionInfo> {
    let (mut r, mut w) = hello(sock).await;
    write_frame(&mut w, &ClientMsg::ListSessions).await.unwrap();
    loop {
        if let ServerMsg::Sessions(list) = read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            return list;
        }
    }
}

async fn names(sock: &std::path::Path) -> Vec<String> {
    list_sessions(sock)
        .await
        .into_iter()
        .map(|s| s.name)
        .collect()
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

fn deleted(msg: &ServerMsg) -> Option<&str> {
    match msg {
        ServerMsg::SessionDeleted { name } => Some(name),
        _ => None,
    }
}

/// Wait for this window to be told `name` ended.
async fn told_ended(r: &mut OwnedReadHalf, name: &str) {
    let (seen, got) = read_until(r, Duration::from_secs(20), |m| deleted(m).is_some()).await;
    let got = got.unwrap_or_else(|| panic!("the window was never told {name} ended; saw {seen:?}"));
    assert_eq!(deleted(&got), Some(name));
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

/// Attach to `name` and prove a live shell answers in it.
async fn assert_live(sock: &std::path::Path, name: &str) -> LayoutSnapshot {
    let (mut r, mut w, l) = attach(sock, name).await;
    type_line(&mut w, l.focused, "printf 'PLY%s\\n' ALIVE").await;
    let (seen, got) = read_until(&mut r, Duration::from_secs(15), |m| {
        matches!(m, ServerMsg::PaneOutput { bytes, .. }
            if String::from_utf8_lossy(bytes).contains("PLYALIVE"))
    })
    .await;
    assert!(got.is_some(), "no live shell in {name}: {seen:?}");
    l
}

/// The pid of the shell in `pane`, as the shell itself says it.
async fn shell_pid(r: &mut OwnedReadHalf, w: &mut OwnedWriteHalf, pane: PaneId) -> i32 {
    type_line(w, pane, "printf 'PID%s=%s;\\n' X $$").await;
    let mut out = String::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::PaneOutput { pane: p, bytes })) =
            timeout(Duration::from_millis(100), read_frame::<_, ServerMsg>(r)).await
            && p == pane
        {
            out.push_str(&String::from_utf8_lossy(&bytes));
            if let Some(rest) = out.split("PIDX=").nth(1)
                && let Some((pid, _)) = rest.split_once(';')
            {
                return pid.parse().expect("a pid");
            }
        }
    }
    panic!("pane {pane:?} never said its pid: {out:?}");
}

/// Rows of a session's tabs added up, for one restored from disk.
fn pane_count(l: &LayoutSnapshot) -> usize {
    fn leaves(t: &ply_protocol::TreeNode) -> usize {
        match t {
            ply_protocol::TreeNode::Leaf(_) => 1,
            ply_protocol::TreeNode::Split { a, b, .. } => leaves(a) + leaves(b),
            ply_protocol::TreeNode::Stack { panes, .. } => panes.len(),
        }
    }
    l.windows.iter().map(|w| leaves(&w.tree)).sum()
}

/// (b) An ordinary `exit`: the windows are told at once, and once the
/// grace is up the session is gone from memory and disk — still gone
/// after a restart — and its name makes a new session.
#[tokio::test]
async fn the_last_shell_exiting_ends_the_session() {
    let dir = Dir::new("ls");
    let (mut daemon, sock) = spawn_daemon(&dir, Some(300)).await;
    let res = timeout(Duration::from_secs(60), async {
        // Another session, with a window of its own: it is not the one
        // that ends, and it stays.
        let (mut keep_r, _keep_w, _) = attach(&sock, "keep").await;
        // Two windows on the one that ends.
        let (mut r, mut w, l) = attach(&sock, "end").await;
        let (mut r2, _w2, _) = attach(&sock, "end").await;
        let pane = l.focused;
        assert_eq!(l.windows.len(), 1);

        type_line(&mut w, pane, "exit").await;
        told_ended(&mut r, "end").await;
        told_ended(&mut r2, "end").await;
        let (seen, _) = read_until(&mut keep_r, Duration::from_millis(300), |_| false).await;
        assert!(
            !seen.iter().any(|m| deleted(m).is_some()),
            "the other session's window was told something ended: {seen:?}"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while names(&sock).await.contains(&"end".to_string()) {
            assert!(Instant::now() < deadline, "ply ls still lists end");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(names(&sock).await.contains(&"keep".to_string()));

        // Off the disk too, not just out of memory: a restart doesn't
        // bring it back.
        daemon.terminate();
        let (_d2, sock) = spawn_daemon(&dir, Some(300)).await;
        let after = names(&sock).await;
        assert!(
            !after.contains(&"end".to_string()),
            "back after a restart: {after:?}"
        );
        assert!(after.contains(&"keep".to_string()), "{after:?}");

        // The name is free: attaching makes a new session with a live
        // shell, not the dead pane back.
        let l3 = assert_live(&sock, "end").await;
        assert_ne!(l3.focused, pane, "the dead pane came back");
    })
    .await;
    res.expect("test timed out");
}

/// (a) The last shell exits and plyd is told to stop inside the grace:
/// the session is still on disk, and a fresh plyd brings it back.
#[tokio::test]
async fn an_ended_session_survives_a_stop_inside_the_grace() {
    let dir = Dir::new("lg");
    let (mut daemon, sock) = spawn_daemon(&dir, Some(60_000)).await;
    let res = timeout(Duration::from_secs(60), async {
        let (mut r, mut w, l) = attach(&sock, "end").await;
        type_line(&mut w, l.focused, "exit").await;
        told_ended(&mut r, "end").await;
        daemon.terminate();

        let (_d2, sock) = spawn_daemon(&dir, Some(60_000)).await;
        let after = names(&sock).await;
        assert!(
            after.contains(&"end".to_string()),
            "lost at a stop: {after:?}"
        );
        assert_live(&sock, "end").await;
    })
    .await;
    res.expect("test timed out");
}

/// (c) A logout's sweep: every shell of two sessions killed, plyd killed
/// outright right after. Both sessions come back on the next start. The
/// real grace, not a test one.
#[tokio::test]
async fn a_mass_kill_then_sigkill_keeps_every_session() {
    let dir = Dir::new("lk");
    let (mut daemon, sock) = spawn_daemon(&dir, None).await;
    let res = timeout(Duration::from_secs(90), async {
        let (mut r1, mut w1, l1) = attach(&sock, "one").await;
        let (mut r2, mut w2, l2) = attach(&sock, "two").await;
        write_frame(
            &mut w2,
            &ClientMsg::SplitPane {
                from: l2.focused,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();
        let (_, got) = read_until(
            &mut r2,
            Duration::from_secs(5),
            |m| matches!(m, ServerMsg::Layout(l) if pane_count(l) == 2),
        )
        .await;
        let Some(ServerMsg::Layout(split)) = got else {
            panic!("no split");
        };
        let mut pids = vec![shell_pid(&mut r1, &mut w1, l1.focused).await];
        for pane in [l2.focused, split.focused] {
            pids.push(shell_pid(&mut r2, &mut w2, pane).await);
        }
        assert_eq!(pids.len(), 3);

        for pid in &pids {
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        told_ended(&mut r1, "one").await;
        told_ended(&mut r2, "two").await;
        // The sweep reaches plyd a couple of seconds later (not a wait for
        // a condition: the gap is the scenario). Then no save, no grace.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = daemon.0.kill();
        let _ = daemon.0.wait();

        let (_d2, sock) = spawn_daemon(&dir, None).await;
        let after = names(&sock).await;
        assert!(
            after.contains(&"one".to_string()) && after.contains(&"two".to_string()),
            "lost in a logout: {after:?}"
        );
        assert_live(&sock, "one").await;
        let l = assert_live(&sock, "two").await;
        eprintln!("two came back with {} pane(s)", pane_count(&l));
    })
    .await;
    res.expect("test timed out");
}

#[tokio::test]
async fn a_tab_or_a_closed_only_tab_does_not_end_the_session() {
    let dir = Dir::new("lt");
    let (_daemon, sock) = spawn_daemon(&dir, Some(300)).await;
    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, l) = attach(&sock, "tabs").await;
        let first = l.focused;
        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        let (_, got) = read_until(
            &mut r,
            Duration::from_secs(5),
            |m| matches!(m, ServerMsg::Layout(l) if l.windows.len() == 2),
        )
        .await;
        let Some(ServerMsg::Layout(l)) = got else {
            panic!("no second tab");
        };
        let second = l.focused;
        assert_ne!(second, first);

        // The second tab's only shell exits: that tab closes, the first
        // is shown, and the session goes on.
        type_line(&mut w, second, "exit").await;
        let (seen, got) = read_until(
            &mut r,
            Duration::from_secs(20),
            |m| matches!(m, ServerMsg::Layout(l) if l.windows.len() == 1),
        )
        .await;
        let Some(ServerMsg::Layout(l)) = got else {
            panic!("the tab never closed: {seen:?}");
        };
        assert_eq!(l.focused, first);
        assert!(!seen.iter().any(|m| deleted(m).is_some()), "{seen:?}");

        // Closing the only tab by hand replaces it with a fresh shell; the
        // old one's exit is not the session's end.
        write_frame(&mut w, &ClientMsg::CloseWindow { index: None })
            .await
            .unwrap();
        let (seen, got) = read_until(
            &mut r,
            Duration::from_secs(5),
            |m| matches!(m, ServerMsg::Layout(l) if l.focused != first),
        )
        .await;
        assert!(got.is_some(), "no fresh tab: {seen:?}");
        let (seen, _) = read_until(
            &mut r,
            Duration::from_secs(3),
            |m| matches!(m, ServerMsg::PaneExit { pane, .. } if *pane == first),
        )
        .await;
        assert!(!seen.iter().any(|m| deleted(m).is_some()), "{seen:?}");
        let (seen, _) = read_until(&mut r, Duration::from_secs(1), |_| false).await;
        assert!(!seen.iter().any(|m| deleted(m).is_some()), "{seen:?}");

        assert!(names(&sock).await.contains(&"tabs".to_string()));
    })
    .await;
    res.expect("test timed out");
}
