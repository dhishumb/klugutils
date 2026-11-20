// `ply run` (ClientMsg::RunIn) and `ply close-pane` (ClosePaneById)
// against a real plyd: a refused run creates nothing, a run lands in a new
// tab with the cwd it was given and takes an attached window's focus,
// `ListSessions` reports what each pane runs, closing a pane gives its
// process time to tidy up on SIGHUP before anything harsher,
// `FocusPaneById` (`ply focus-pane`) goes back to a running pane,
// `RunPlace::SplitAt` (`ply run --at`) splits beside the pane named, on
// the side and at the share asked for in a manual tab, and `StopDaemon`
// (`ply daemon stop`) won't end running shells unforced.

use std::process::{Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, RunPlace, RunSplit, ServerMsg, SessionInfo,
    SplitDir, TreeNode, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

async fn connect(sock: &std::path::Path) -> (OwnedReadHalf, OwnedWriteHalf) {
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

/// One request on a fresh connection, the way the CLI does it.
async fn ask(sock: &std::path::Path, msg: ClientMsg) -> ServerMsg {
    let (mut r, mut w) = connect(sock).await;
    write_frame(&mut w, &msg).await.unwrap();
    read_frame::<_, ServerMsg>(&mut r).await.unwrap()
}

async fn sessions(sock: &std::path::Path) -> Vec<SessionInfo> {
    match ask(sock, ClientMsg::ListSessions).await {
        ServerMsg::Sessions(list) => list,
        other => panic!("expected Sessions, got {other:?}"),
    }
}

fn run(session: &str, create: bool, cwd: &std::path::Path, script: &str) -> ClientMsg {
    ClientMsg::RunIn {
        session: session.into(),
        create,
        place: RunPlace::Tab { master: None },
        cwd: Some(cwd.to_string_lossy().into_owned()),
        title: Some("job".into()),
        cmd: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: vec![],
    }
}

/// A scratch plyd in its own short /tmp dir. Dropping it kills the daemon
/// and removes the dir, so a failed assert can't leave one running.
struct Plyd {
    child: std::process::Child,
    tmp: std::path::PathBuf,
    sock: std::path::PathBuf,
}

impl Plyd {
    async fn start(tag: &str) -> Plyd {
        let bin = bin_path();
        assert!(bin.exists(), "plyd not built at {bin:?}");
        let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let child = Command::new(&bin)
            .env("XDG_RUNTIME_DIR", &tmp)
            .env("PLY_STATE_DIR", &tmp)
            .env("PLY_NO_RC", "1")
            .env_remove("HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn plyd");
        let sock = tmp.join("ply/sock");
        for _ in 0..100 {
            if sock.exists() && UnixStream::connect(&sock).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        Plyd { child, tmp, sock }
    }

    fn exited(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }
}

impl Drop for Plyd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

#[tokio::test]
async fn run_in_a_session_then_close_the_pane_gently() {
    let mut plyd = Plyd::start("ri").await;
    let sock = plyd.sock.clone();
    let work = plyd.tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = std::fs::canonicalize(&work).unwrap();
    let hup_file = work.join("hup");

    // On SIGHUP, take a second over it (longer than the 200 ms the old
    // kill allowed before SIGKILL), then leave a file behind.
    let script = format!(
        "trap 'sleep 1; echo tidy > {}; exit 0' HUP; printf 'PLY%s\\n' MARKER; \
         while :; do sleep 0.1; done",
        hup_file.display()
    );

    let res = timeout(Duration::from_secs(40), async {
        // 1. No session, no `create`: refused, and nothing is left behind.
        match ask(&sock, run("proj", false, &work, &script)).await {
            ServerMsg::Error(e) => assert!(e.contains("no such session"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }
        assert!(
            sessions(&sock).await.iter().all(|s| s.name != "proj"),
            "a refused run created the session"
        );

        // 2. With `create`: the command is the new session's only tab, not
        //    a second one beside a shell nobody asked for.
        let (pane, window) = match ask(&sock, run("proj", true, &work, &script)).await {
            ServerMsg::Spawned {
                pane,
                window,
                clients,
                ..
            } => {
                assert_eq!(clients, 0);
                (pane, window)
            }
            other => panic!("expected Spawned, got {other:?}"),
        };
        assert_eq!(window, 0);

        // 3. ListSessions says where it runs and that it isn't a shell at
        //    a prompt.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let list = sessions(&sock).await;
            let s = list.iter().find(|s| s.name == "proj").expect("session");
            assert_eq!(s.windows.len(), 1, "one tab: {s:?}");
            assert_eq!(s.windows[0].panes.len(), 1, "one pane: {s:?}");
            let job = &s.windows[0].panes[0];
            assert_eq!(job.id, pane);
            assert_eq!(job.name, "job");
            assert!(job.focused, "the new pane is the session's focus");
            assert!(!job.idle, "a ply run pane is never idle");
            if job.cwd == work.to_string_lossy() {
                assert!(!job.process.is_empty());
                break;
            }
            assert!(std::time::Instant::now() < deadline, "never settled: {s:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // 4. An attached window: a second run takes its focus and asks it
        //    to come forward. The first job's output shows it ran.
        let (mut r, mut w) = connect(&sock).await;
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "proj".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        // The replays follow `Attached`; the run must come after it, or
        // its Raise goes out before this client is listening.
        let mut saw_marker = false;
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { .. } => {}
            other => panic!("expected Attached, got {other:?}"),
        }
        let second = match ask(&sock, run("proj", false, &work, "sleep 30")).await {
            ServerMsg::Spawned { pane, clients, .. } => {
                assert_eq!(clients, 1);
                pane
            }
            other => panic!("expected Spawned, got {other:?}"),
        };
        let (mut raised, mut focused) = (false, false);
        while !(raised && focused && saw_marker) {
            let m = timeout(Duration::from_secs(10), read_frame::<_, ServerMsg>(&mut r))
                .await
                .unwrap_or_else(|_| {
                    panic!("stuck: raised={raised} focused={focused} marker={saw_marker}")
                })
                .unwrap();
            match m {
                // On the screen the attach replays, or printed since.
                ServerMsg::PaneReplay { pane: p, bytes }
                | ServerMsg::PaneOutput { pane: p, bytes }
                    if p == pane =>
                {
                    saw_marker |= String::from_utf8_lossy(&bytes).contains("PLYMARKER");
                }
                ServerMsg::Layout(l) => focused |= l.focused == second,
                ServerMsg::Raise => raised = true,
                _ => {}
            }
        }

        // 5. close-pane: refused when the session or the label is wrong,
        //    and then nothing is signalled…
        for (session, name) in [(Some("other"), None), (None, Some("not-job"))] {
            let msg = ClientMsg::ClosePaneById {
                pane,
                session: session.map(String::from),
                name: name.map(String::from),
            };
            match ask(&sock, msg).await {
                ServerMsg::Error(e) => assert!(e.contains("not"), "{e}"),
                other => panic!("expected Error, got {other:?}"),
            }
        }
        // …otherwise SIGHUP, and the pane outlives the old 200 ms grace,
        // so the trap gets to finish.
        let msg = ClientMsg::ClosePaneById {
            pane,
            session: Some("proj".into()),
            name: Some("job".into()),
        };
        match ask(&sock, msg).await {
            ServerMsg::Ack => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !hup_file.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the SIGHUP trap never finished: killed too soon?"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // …and then the pane is gone.
        loop {
            let list = sessions(&sock).await;
            let s = list.iter().find(|s| s.name == "proj").unwrap();
            if s.windows
                .iter()
                .all(|w| w.panes.iter().all(|p| p.id != pane))
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "pane never closed");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let msg = ClientMsg::ClosePaneById {
            pane: PaneId(9999),
            session: None,
            name: None,
        };
        match ask(&sock, msg).await {
            ServerMsg::Error(e) => assert!(e.contains("no such pane"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }

        // 6. `ply daemon stop` won't end running shells unless forced…
        match ask(&sock, ClientMsg::StopDaemon { force: false }).await {
            ServerMsg::Error(e) => assert!(e.contains("proj"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }
        assert!(UnixStream::connect(&sock).await.is_ok(), "stopped anyway");
        // …and forced, it saves and goes.
        match ask(&sock, ClientMsg::StopDaemon { force: true }).await {
            ServerMsg::Ack => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !plyd.exited() {
            assert!(std::time::Instant::now() < deadline, "plyd never exited");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!sock.exists(), "the socket outlived the daemon");
    })
    .await;
    res.expect("test timed out");
}

/// `ply focus-pane` (FocusPaneById): a launcher goes back to a command it
/// started. A wrong session or label changes nothing; the right one makes
/// the pane's tab active, gives the pane every attached window's focus
/// and raises them; with no window it still becomes the session's focus,
/// for the window the caller then opens.
#[tokio::test]
async fn focus_pane_goes_back_to_a_running_pane() {
    let plyd = Plyd::start("fp").await;
    let sock = plyd.sock.clone();
    let work = std::fs::canonicalize(&plyd.tmp).unwrap();

    let res = timeout(Duration::from_secs(40), async {
        let spawned = |m: ServerMsg| match m {
            ServerMsg::Spawned { pane, window, .. } => (pane, window),
            other => panic!("expected Spawned, got {other:?}"),
        };
        // Tab 1 the job, tab 2 something else.
        let (job, job_tab) = spawned(ask(&sock, run("proj", true, &work, "sleep 30")).await);
        let mut other_run = run("proj", false, &work, "sleep 30");
        if let ClientMsg::RunIn { title, .. } = &mut other_run {
            *title = Some("other".into());
        }
        let (other, _) = spawned(ask(&sock, other_run).await);
        let focus_of = |list: &[SessionInfo]| {
            let s = list.iter().find(|s| s.name == "proj").unwrap();
            let active = s.windows.iter().position(|w| w.active);
            let focused = s
                .windows
                .iter()
                .flat_map(|w| &w.panes)
                .find(|p| p.focused)
                .map(|p| p.id);
            (active, focused)
        };
        assert_eq!(focus_of(&sessions(&sock).await), (Some(1), Some(other)));

        // A wrong session, a wrong label, a pane that isn't there: refused,
        // and the focus stays where it was.
        let focus = |pane, session: Option<&str>, name: Option<&str>| ClientMsg::FocusPaneById {
            pane,
            session: session.map(String::from),
            name: name.map(String::from),
        };
        for (pane, session, name, says) in [
            (
                job,
                Some("elsewhere"),
                None,
                "is in session proj, not elsewhere",
            ),
            (job, None, Some("other"), "is named \"job\", not \"other\""),
            (PaneId(9999), None, None, "no such pane"),
        ] {
            match ask(&sock, focus(pane, session, name)).await {
                ServerMsg::Error(e) => assert!(e.contains(says), "{e}"),
                other => panic!("expected Error, got {other:?}"),
            }
        }
        assert_eq!(focus_of(&sessions(&sock).await), (Some(1), Some(other)));

        // No window open: the job becomes the session's focus, and the
        // reply says nobody is looking, so the caller opens a window.
        match ask(&sock, focus(job, Some("proj"), Some("job"))).await {
            ServerMsg::Spawned {
                session,
                pane,
                window,
                clients,
            } => {
                assert_eq!(
                    (session.as_str(), pane, window, clients),
                    ("proj", job, job_tab, 0)
                );
            }
            other => panic!("expected Spawned, got {other:?}"),
        }
        assert_eq!(
            focus_of(&sessions(&sock).await),
            (Some(job_tab as usize), Some(job))
        );

        // An attached window on the other tab: it is moved to the job's
        // tab, focused on it, and raised.
        let (mut r, mut w) = connect(&sock).await;
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "proj".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { .. } => {}
            other => panic!("expected Attached, got {other:?}"),
        }
        write_frame(&mut w, &ClientMsg::FocusPane { pane: other })
            .await
            .unwrap();
        match ask(&sock, focus(job, None, None)).await {
            ServerMsg::Spawned { clients, .. } => assert_eq!(clients, 1),
            other => panic!("expected Spawned, got {other:?}"),
        }
        let (mut raised, mut on_job) = (false, false);
        while !(raised && on_job) {
            let m = timeout(Duration::from_secs(10), read_frame::<_, ServerMsg>(&mut r))
                .await
                .unwrap_or_else(|_| panic!("stuck: raised={raised} on_job={on_job}"))
                .unwrap();
            match m {
                ServerMsg::Layout(l) => {
                    on_job = l.focused == job && l.active == job_tab as usize;
                }
                ServerMsg::Raise => raised = true,
                _ => {}
            }
        }
    })
    .await;
    res.expect("test timed out");
}

#[tokio::test]
async fn run_at_splits_beside_the_pane_named() {
    let plyd = Plyd::start("ra").await;
    let sock = plyd.sock.clone();
    let work = std::fs::canonicalize(&plyd.tmp).unwrap();

    let res = timeout(Duration::from_secs(40), async {
        let spawned = |m: ServerMsg| match m {
            ServerMsg::Spawned { pane, window, .. } => (pane, window),
            other => panic!("expected Spawned, got {other:?}"),
        };
        let titled = |session: &str, create, title: &str| {
            let mut m = run(session, create, &work, "sleep 30");
            if let ClientMsg::RunIn { title: t, .. } = &mut m {
                *t = Some(title.into());
            }
            m
        };
        // proj: tab 1 the job, tab 2 something else (and the focus).
        // side: a session of its own.
        let (job, job_tab) = spawned(ask(&sock, run("proj", true, &work, "sleep 30")).await);
        let (other, _) = spawned(ask(&sock, titled("proj", false, "other")).await);
        let (stranger, _) = spawned(ask(&sock, titled("side", true, "job")).await);
        let at = |session: &str, create, pane, name: Option<&str>| {
            let mut m = titled(session, create, "beside");
            if let ClientMsg::RunIn { place, .. } = &mut m {
                *place = RunPlace::SplitAt {
                    split: RunSplit::new(SplitDir::Vertical),
                    pane,
                    name: name.map(String::from),
                };
            }
            m
        };
        let shape = |list: &[SessionInfo]| {
            let mut v: Vec<(String, Vec<Vec<PaneId>>)> = list
                .iter()
                .map(|s| {
                    let tabs = s
                        .windows
                        .iter()
                        .map(|w| w.panes.iter().map(|p| p.id).collect())
                        .collect();
                    (s.name.clone(), tabs)
                })
                .collect();
            v.sort();
            v
        };
        let before = shape(&sessions(&sock).await);
        let focused = |list: &[SessionInfo]| {
            let s = list.iter().find(|s| s.name == "proj").unwrap();
            s.windows
                .iter()
                .flat_map(|w| &w.panes)
                .find(|p| p.focused)
                .map(|p| p.id)
        };
        assert_eq!(focused(&sessions(&sock).await), Some(other));

        // A pane in another session, a wrong label, a pane that isn't
        // there, a session that doesn't hold it even with --new: refused,
        // and nothing is made anywhere.
        for (msg, says) in [
            (
                at("proj", false, stranger, None),
                "is in session side, not proj",
            ),
            (
                at("proj", false, job, Some("other")),
                "is named \"job\", not \"other\"",
            ),
            (at("proj", false, PaneId(9999), None), "no such pane: 9999"),
            (
                at("fresh", true, job, None),
                "is in session proj, not fresh",
            ),
        ] {
            match ask(&sock, msg).await {
                ServerMsg::Error(e) => assert!(e.contains(says), "{e}"),
                other => panic!("expected Error, got {other:?}"),
            }
        }
        assert_eq!(shape(&sessions(&sock).await), before);
        assert_eq!(focused(&sessions(&sock).await), Some(other));

        // The job's tab gets the new pane beside it, that tab becomes the
        // active one, and the new pane has the focus.
        let (new, tab) = spawned(ask(&sock, at("proj", false, job, Some("job"))).await);
        assert_eq!(tab, job_tab);
        let list = sessions(&sock).await;
        let proj = list.iter().find(|s| s.name == "proj").unwrap();
        let w = &proj.windows[job_tab as usize];
        assert!(w.active);
        assert_eq!(w.panes.iter().map(|p| p.id).collect::<Vec<_>>(), [job, new]);
        assert!(w.panes.iter().any(|p| p.id == new && p.focused));

        // A floating pane is refused (`other` is alone in its tab, so
        // the new pane is the one that can float).
        let (mut r, mut w) = connect(&sock).await;
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "proj".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { .. } => {}
            other => panic!("expected Attached, got {other:?}"),
        }
        write_frame(&mut w, &ClientMsg::FocusPane { pane: new })
            .await
            .unwrap();
        write_frame(&mut w, &ClientMsg::FloatPane { pane: new })
            .await
            .unwrap();
        loop {
            match timeout(Duration::from_secs(10), read_frame::<_, ServerMsg>(&mut r))
                .await
                .expect("the pane never floated")
                .unwrap()
            {
                ServerMsg::Layout(l)
                    if l.windows
                        .iter()
                        .flat_map(|w| &w.floating)
                        .any(|f| f.pane == new) =>
                {
                    break;
                }
                _ => {}
            }
        }
        match ask(&sock, at("proj", false, new, None)).await {
            ServerMsg::Error(e) => assert!(e.contains("is floating"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }
        // `ls --json` says which panes float, so a launcher can leave them
        // out of its split targets instead of learning from a refusal.
        let floats: Vec<(PaneId, bool)> = sessions(&sock)
            .await
            .iter()
            .filter(|s| s.name == "proj")
            .flat_map(|s| &s.windows[job_tab as usize].panes)
            .map(|p| (p.id, p.floating))
            .collect();
        assert_eq!(floats, [(job, false), (new, true)]);
    })
    .await;
    res.expect("test timed out");
}

/// Pluck's debug tab: the app's output opens a manual tab in a `debug`
/// session made for it, the debugger goes to its left at 65%, a shell
/// below the output. A dwm tab ignores the side and the share, as it
/// always ignored the direction.
#[tokio::test]
async fn run_split_left_at_a_share_in_a_manual_tab() {
    let plyd = Plyd::start("rl").await;
    let sock = plyd.sock.clone();
    let work = std::fs::canonicalize(&plyd.tmp).unwrap();

    let res = timeout(Duration::from_secs(40), async {
        let spawned = |m: ServerMsg| match m {
            ServerMsg::Spawned { pane, window, .. } => (pane, window),
            other => panic!("expected Spawned, got {other:?}"),
        };
        let place = |place: RunPlace, create: bool| {
            let mut m = run("debug", create, &work, "sleep 30");
            if let ClientMsg::RunIn { place: p, .. } = &mut m {
                *p = place;
            }
            m
        };
        let split = |dir, before, size| RunSplit { dir, before, size };
        let tab = |master| RunPlace::Tab {
            master: Some(master),
        };
        let at = |pane, s| RunPlace::SplitAt {
            split: s,
            pane,
            name: None,
        };
        let (app, _) = spawned(ask(&sock, place(tab(false), true)).await);
        let left = split(SplitDir::Vertical, true, Some(65));
        let (kludge, t) = spawned(ask(&sock, place(at(app, left), false)).await);
        let below = split(SplitDir::Horizontal, false, None);
        let (shell, _) = spawned(ask(&sock, place(at(app, below), false)).await);
        assert_eq!(t, 0);

        // The layout an attached window is sent says where each pane is.
        let (mut r, mut w) = connect(&sock).await;
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "debug".into(),
                cols: 100,
                rows: 40,
            },
        )
        .await
        .unwrap();
        let layout = loop {
            let m = timeout(Duration::from_secs(10), read_frame::<_, ServerMsg>(&mut r))
                .await
                .expect("no layout")
                .unwrap();
            if let ServerMsg::Layout(l) = m {
                break l;
            }
        };
        // Kludge | (app over shell), the left side 65% of the width.
        let win = &layout.windows[0];
        assert!(!win.master, "--tiling manual");
        let TreeNode::Split {
            dir: SplitDir::Vertical,
            ratio,
            a,
            b,
        } = &win.tree
        else {
            panic!("expected a side-by-side split: {:?}", win.tree)
        };
        assert!((ratio - 0.65).abs() < 1e-4, "debugger share {ratio}");
        assert!(matches!(**a, TreeNode::Leaf(p) if p == kludge), "{a:?}");
        let TreeNode::Split {
            dir: SplitDir::Horizontal,
            a: top,
            b: bottom,
            ..
        } = &**b
        else {
            panic!("expected the app over the shell: {b:?}")
        };
        assert!(matches!(**top, TreeNode::Leaf(p) if p == app), "{top:?}");
        assert!(
            matches!(**bottom, TreeNode::Leaf(p) if p == shell),
            "{bottom:?}"
        );

        // A dwm tab puts an arrival in dwm order: `left` doesn't move it
        // in front of the master.
        let (master, dwm_tab) = spawned(ask(&sock, place(tab(true), false)).await);
        let (extra, _) = spawned(ask(&sock, place(at(master, left), false)).await);
        let list = sessions(&sock).await;
        let d = list.iter().find(|s| s.name == "debug").unwrap();
        let ids: Vec<PaneId> = d.windows[dwm_tab as usize]
            .panes
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, [master, extra]);
    })
    .await;
    res.expect("test timed out");
}

/// A scratch daemon nobody ran anything in, the kind a launcher's tests
/// leave behind: `ply daemon stop` ends it without `--force`.
#[tokio::test]
async fn an_idle_daemon_stops_when_asked() {
    let mut plyd = Plyd::start("st").await;
    let res = timeout(Duration::from_secs(20), async {
        match ask(&plyd.sock, ClientMsg::StopDaemon { force: false }).await {
            ServerMsg::Ack => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        while !plyd.exited() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    res.expect("plyd never exited");
}
