// Moving a live pane between sessions. The pane's PTY lives in the
// session's pane map rather than in its window tree, so the move is
// bookkeeping plus retargeting where the reader thread publishes — and the
// process on the other end never notices.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir, TreeNode,
    read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn leaf_count(t: &TreeNode) -> usize {
    match t {
        TreeNode::Leaf(_) => 1,
        TreeNode::Split { a, b, .. } => leaf_count(a) + leaf_count(b),
        TreeNode::Stack { panes, .. } => panes.len(),
    }
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
    let child = Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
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
    (child, sock)
}

async fn attach(
    sock: &std::path::Path,
    name: &str,
) -> (OwnedReadHalf, OwnedWriteHalf, LayoutSnapshot) {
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

async fn wait_layout(
    r: &mut OwnedReadHalf,
    pred: impl Fn(&LayoutSnapshot) -> bool,
) -> LayoutSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::Layout(l))) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
            && pred(&l)
        {
            return l;
        }
    }
    panic!("no matching Layout in time");
}

/// Print a marker in `pane` and wait until the shell has actually run it.
/// The typed line the shell echoes holds "PLY%s" and "MOVED" separately,
/// never the joined word, so seeing "PLYMOVED" means it ran.
async fn print_marker(r: &mut OwnedReadHalf, w: &mut OwnedWriteHalf, pane: PaneId) {
    write_frame(
        w,
        &ClientMsg::SendInput {
            pane,
            bytes: b"printf 'PLY%s\\n' MOVED\n".to_vec(),
        },
    )
    .await
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::PaneOutput { bytes, .. })) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
            && String::from_utf8_lossy(&bytes).contains("PLYMOVED")
        {
            return;
        }
    }
    panic!("shell never printed the marker");
}

#[tokio::test]
async fn pane_moves_to_another_session_with_its_process() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}mv", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let res = timeout(Duration::from_secs(60), async {
        // Session "a" with two panes; the marked one is the one we move.
        let (mut ra, mut wa, la) = attach(&sock, "a").await;
        let first = la.focused;
        write_frame(
            &mut wa,
            &ClientMsg::SplitPane {
                from: first,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();
        let la = wait_layout(&mut ra, |l| leaf_count(&l.tree) == 2).await;
        let moving = la.focused;
        print_marker(&mut ra, &mut wa, moving).await;

        // Session "b" on a second connection, watching.
        let (mut rb, _wb, lb) = attach(&sock, "b").await;
        assert_eq!(leaf_count(&lb.tree), 1, "b starts with one pane");

        write_frame(
            &mut wa,
            &ClientMsg::MovePaneTo {
                pane: moving,
                session: "b".into(),
                window: 0,
            },
        )
        .await
        .unwrap();

        // b gains the pane, and its screen is replayed rather than left
        // blank until the process happens to print again.
        let mut saw_pane = false;
        let mut saw_marker = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline && !(saw_pane && saw_marker) {
            match timeout(
                Duration::from_millis(300),
                read_frame::<_, ServerMsg>(&mut rb),
            )
            .await
            {
                Ok(Ok(ServerMsg::Layout(l))) if leaf_count(&l.tree) == 2 => saw_pane = true,
                Ok(Ok(ServerMsg::PaneReplay { pane, bytes }))
                    if pane == moving && String::from_utf8_lossy(&bytes).contains("PLYMOVED") =>
                {
                    saw_marker = true
                }
                _ => {}
            }
        }
        assert!(saw_pane, "session b never saw the pane arrive");
        assert!(
            saw_marker,
            "the moved pane's screen was not replayed into b"
        );

        // And a is down to one pane.
        let la = wait_layout(&mut ra, |l| leaf_count(&l.tree) == 1).await;
        assert!(
            !ply_protocol_leaves(&la.tree).contains(&moving),
            "a still lists the pane it gave away"
        );
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("move test timed out");
}

fn ply_protocol_leaves(t: &TreeNode) -> Vec<PaneId> {
    match t {
        TreeNode::Leaf(id) => vec![*id],
        TreeNode::Split { a, b, .. } => {
            let mut v = ply_protocol_leaves(a);
            v.extend(ply_protocol_leaves(b));
            v
        }
        TreeNode::Stack { panes, .. } => panes.clone(),
    }
}

async fn list_sessions(r: &mut OwnedReadHalf, w: &mut OwnedWriteHalf) -> Vec<String> {
    write_frame(w, &ClientMsg::ListSessions).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::Sessions(list))) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
        {
            return list.into_iter().map(|s| s.name).collect();
        }
    }
    panic!("no Sessions reply");
}

/// Moving the only pane of tab 1 to tab 2 removes tab 1 — which shifts
/// "tab 2" down to index 0. The pane has to land in the tab the user
/// chose, not the one that slid into its index.
#[tokio::test]
async fn same_session_move_lands_in_the_chosen_tab() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}mvi", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l) = attach(&sock, "i").await;
        let p0 = l.focused;
        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        wait_layout(&mut r, |l| l.windows.len() == 2).await;
        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        wait_layout(&mut r, |l| l.windows.len() == 3).await;
        // Tabs [1: p0] [2: q] [3: s]; from tab 1, send p0 to tab 2.
        write_frame(&mut w, &ClientMsg::FocusWindow { index: 0 })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.active == 0).await;
        write_frame(
            &mut w,
            &ClientMsg::MovePaneTo {
                pane: p0,
                session: "i".into(),
                window: 1,
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| l.windows.len() == 2).await;
        let two = l
            .windows
            .iter()
            .find(|w| w.name == "2")
            .expect("tab 2 survives");
        let three = l
            .windows
            .iter()
            .find(|w| w.name == "3")
            .expect("tab 3 survives");
        assert!(
            ply_protocol_leaves(&two.tree).contains(&p0),
            "pane went to tab 2 as chosen, got tabs {:?}",
            l.windows
                .iter()
                .map(|w| (&w.name, leaf_count(&w.tree)))
                .collect::<Vec<_>>()
        );
        assert!(
            !ply_protocol_leaves(&three.tree).contains(&p0),
            "pane is not in tab 3"
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

/// A move that is refused must do nothing — including not creating the
/// session it was going to move into.
#[tokio::test]
async fn refused_move_creates_no_session() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}mvr", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l) = attach(&sock, "solo").await;
        let only = l.focused;
        let _ = read_frame::<_, ServerMsg>(&mut r).await; // initial replay
        write_frame(
            &mut w,
            &ClientMsg::MovePaneTo {
                pane: only,
                session: "ghost".into(),
                window: 0,
            },
        )
        .await
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut refused = false;
        while std::time::Instant::now() < deadline && !refused {
            if let Ok(Ok(ServerMsg::Error(e))) = timeout(
                Duration::from_millis(300),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            {
                assert!(e.contains("only pane"), "unexpected error: {e}");
                refused = true;
            }
        }
        assert!(refused, "moving a session's only pane must be refused");
        let names = list_sessions(&mut r, &mut w).await;
        assert!(
            !names.contains(&"ghost".to_string()),
            "refused move created {names:?}"
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

/// The target tab's focused pane can be a float, which can't be split.
/// The arrival goes next to a tiled pane instead of failing.
#[tokio::test]
async fn move_into_a_tab_whose_focus_is_floating() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}mvf", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        // Target "t": two tiled panes, then float the focused one.
        let (mut rt, mut wt, lt) = attach(&sock, "t").await;
        write_frame(
            &mut wt,
            &ClientMsg::SplitPane {
                from: lt.focused,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();
        let lt = wait_layout(&mut rt, |l| leaf_count(&l.tree) == 2).await;
        write_frame(&mut wt, &ClientMsg::FloatPane { pane: lt.focused })
            .await
            .unwrap();
        let lt = wait_layout(&mut rt, |l| !l.windows[0].floating.is_empty()).await;
        assert_eq!(leaf_count(&lt.tree), 1);
        let float = lt.windows[0].floating[0].pane;
        assert_eq!(lt.focused, float, "focus is the float");

        // Source "s": two panes, move one into "t".
        let (mut rs, mut ws, ls) = attach(&sock, "s").await;
        write_frame(
            &mut ws,
            &ClientMsg::SplitPane {
                from: ls.focused,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();
        let ls = wait_layout(&mut rs, |l| leaf_count(&l.tree) == 2).await;
        let moving = ls.focused;
        write_frame(
            &mut ws,
            &ClientMsg::MovePaneTo {
                pane: moving,
                session: "t".into(),
                window: 0,
            },
        )
        .await
        .unwrap();
        let lt = wait_layout(&mut rt, |l| leaf_count(&l.tree) == 2).await;
        assert!(
            ply_protocol_leaves(&lt.tree).contains(&moving),
            "arrived tiled"
        );
        assert_eq!(lt.windows[0].floating.len(), 1, "the float is still there");
        wait_layout(&mut rs, |l| leaf_count(&l.tree) == 1).await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}
