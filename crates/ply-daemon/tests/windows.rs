// Windows (tabs) inside a session: create / focus / close, zoom, sync
// input fan-out, break-pane, and persistence across a daemon restart.

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir, read_frame,
    write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn short_tempdir(tag: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()))
}

/// Manual tiling: these tests place panes by hand and check where they
/// land, which dwm tiling (the default) would re-tile out from under
/// them. `master_layout.rs` covers that mode.
async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
    let cfg = tmp.join("config.toml");
    std::fs::write(&cfg, "[layout]\ntiling = \"manual\"\n").unwrap();
    let child = Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
        .env("PLY_NO_RC", "1")
        .env("PLY_CONFIG", &cfg)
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

/// Read frames until a Layout satisfies `pred` (or 5 s pass).
async fn wait_layout(
    r: &mut OwnedReadHalf,
    pred: impl Fn(&LayoutSnapshot) -> bool,
) -> LayoutSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::Layout(l))) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
            && pred(&l)
        {
            return l;
        }
    }
    panic!("no matching Layout within 5 s");
}

#[tokio::test]
async fn new_focus_close_windows() {
    let tmp = short_tempdir("wa");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, l0) = attach(&sock, "w").await;
        assert_eq!(l0.windows.len(), 1);
        assert_eq!(l0.active, 0);
        let first_pane = l0.focused;

        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        let l = wait_layout(&mut r, |l| l.windows.len() == 2).await;
        assert_eq!(l.active, 1);
        assert_ne!(l.focused, first_pane, "new window has its own pane");
        assert_eq!(l.windows[1].name, "2");

        write_frame(&mut w, &ClientMsg::FocusWindow { index: 0 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.active == 0).await;
        assert_eq!(l.focused, first_pane);

        write_frame(&mut w, &ClientMsg::CycleWindow { delta: 1 })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.active == 1).await;

        write_frame(
            &mut w,
            &ClientMsg::RenameWindow {
                index: None,
                name: "logs".into(),
            },
        )
        .await
        .unwrap();
        wait_layout(&mut r, |l| l.windows[1].name == "logs").await;

        write_frame(&mut w, &ClientMsg::CloseWindow { index: Some(1) })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows.len() == 1).await;
        assert_eq!(l.active, 0);
        assert_eq!(l.focused, first_pane);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

#[tokio::test]
async fn zoom_sync_and_break_pane() {
    let tmp = short_tempdir("wb");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l0) = attach(&sock, "z").await;
        let a = l0.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: a,
                dir: SplitDir::Vertical,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 2
        })
        .await;
        let b = l.focused;
        assert_ne!(a, b);

        // Zoom the focused pane, then unzoom.
        write_frame(&mut w, &ClientMsg::ToggleZoom { pane: None })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.windows[0].zoomed == Some(b)).await;
        write_frame(&mut w, &ClientMsg::ToggleZoom { pane: None })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.windows[0].zoomed.is_none()).await;

        // Sync: one keystroke stream reaches both shells.
        write_frame(&mut w, &ClientMsg::ToggleSync).await.unwrap();
        wait_layout(&mut r, |l| l.windows[0].sync).await;
        // Let both shells settle before typing.
        tokio::time::sleep(Duration::from_millis(800)).await;
        write_frame(
            &mut w,
            &ClientMsg::SendInput {
                pane: b,
                bytes: b"echo SYNC_MARK_7\n".to_vec(),
            },
        )
        .await
        .unwrap();
        let mut seen: HashMap<PaneId, Vec<u8>> = HashMap::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(ServerMsg::PaneOutput { pane, bytes })) = timeout(
                Duration::from_millis(200),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            {
                seen.entry(pane).or_default().extend_from_slice(&bytes);
            }
            let hit = |p: PaneId| {
                seen.get(&p)
                    .map(|v| v.windows(11).filter(|w| w == b"SYNC_MARK_7").count() >= 2)
                    .unwrap_or(false)
            };
            if hit(a) && hit(b) {
                break;
            }
        }
        let hit = |p: PaneId| {
            seen.get(&p)
                .map(|v| v.windows(11).filter(|w| w == b"SYNC_MARK_7").count() >= 2)
                .unwrap_or(false)
        };
        assert!(hit(a) && hit(b), "sync input did not reach both panes");
        write_frame(&mut w, &ClientMsg::ToggleSync).await.unwrap();
        wait_layout(&mut r, |l| !l.windows[0].sync).await;

        // Break pane b into its own window.
        write_frame(&mut w, &ClientMsg::BreakPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows.len() == 2).await;
        assert_eq!(l.active, 1);
        assert_eq!(l.focused, b);
        assert_eq!(
            ply_mux::leaves(&ply_mux::from_wire(&l.windows[0].tree)),
            vec![a]
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

#[tokio::test]
async fn swap_pane_exchanges_positions() {
    let tmp = short_tempdir("wd");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, l0) = attach(&sock, "s").await;
        let a = l0.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: a,
                dir: SplitDir::Vertical,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 2
        })
        .await;
        let b = l.focused;
        assert_eq!(ply_mux::leaves(&ply_mux::from_wire(&l.tree)), vec![a, b]);
        write_frame(
            &mut w,
            &ClientMsg::SwapPane {
                pane: b,
                dir: Some(ply_protocol::FocusMove::Left),
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)) == vec![b, a]
        })
        .await;
        assert_eq!(l.focused, b, "focus follows the moved pane");
        write_frame(&mut w, &ClientMsg::SwapPane { pane: b, dir: None })
            .await
            .unwrap();
        wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)) == vec![a, b]
        })
        .await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

#[tokio::test]
async fn floating_panes_lifecycle() {
    let tmp = short_tempdir("wf");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l0) = attach(&sock, "f").await;
        let a = l0.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: a,
                dir: SplitDir::Vertical,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 2
        })
        .await;
        let b = l.focused;

        // Float b: leaves the tree, appears in the floating layer, focused.
        write_frame(&mut w, &ClientMsg::FloatPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].floating.len() == 1).await;
        assert!(l.windows[0].floating_visible);
        assert_eq!(l.windows[0].floating[0].pane, b);
        assert_eq!(ply_mux::leaves(&ply_mux::from_wire(&l.tree)), vec![a]);
        assert_eq!(l.focused, b);
        let fr = l.windows[0].floating[0];
        assert!(fr.w >= 4 && fr.h >= 2 && fr.x + fr.w <= 80 && fr.y + fr.h <= 24);

        // Hide the layer: focus goes back to the tile.
        write_frame(&mut w, &ClientMsg::ToggleFloating)
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| !l.windows[0].floating_visible).await;
        assert_eq!(l.focused, a);
        write_frame(&mut w, &ClientMsg::ToggleFloating)
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].floating_visible).await;
        assert_eq!(l.focused, b);

        // Nudge and grow it.
        write_frame(
            &mut w,
            &ClientMsg::MoveFloat {
                pane: b,
                dx: 4,
                dy: 0,
            },
        )
        .await
        .unwrap();
        wait_layout(&mut r, |l| l.windows[0].floating[0].x == fr.x + 4).await;

        // A second float via NewFloatingPane, then embed b back.
        write_frame(&mut w, &ClientMsg::NewFloatingPane)
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.windows[0].floating.len() == 2).await;
        write_frame(&mut w, &ClientMsg::FloatPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].floating.len() == 1).await;
        assert!(ply_mux::leaves(&ply_mux::from_wire(&l.tree)).contains(&b));
        assert_eq!(l.focused, b);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("timed out");

    // Floats survive a daemon restart.
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(10), async {
        let (_r, _w, l) = attach(&sock, "f").await;
        assert_eq!(l.windows[0].floating.len(), 1, "float restored");
        assert!(l.windows[0].floating_visible);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("restart phase timed out");
}

#[tokio::test]
async fn stacked_panes_share_a_slot() {
    let tmp = short_tempdir("ws");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l0) = attach(&sock, "s").await;
        let a = l0.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: a,
                dir: SplitDir::Horizontal,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 2
        })
        .await;
        let b = l.focused;
        let rect = |l: &LayoutSnapshot| ply_mux::Rect::new(0, 0, l.cols, l.rows);

        // Stack b with a: one content rect (b), one bar (a).
        write_frame(&mut w, &ClientMsg::StackPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::from_wire(&l.tree).layout(rect(l)).len() == 1
        })
        .await;
        let tree = ply_mux::from_wire(&l.tree);
        assert_eq!(l.focused, b);
        assert_eq!(tree.layout(rect(&l))[0].0, b);
        let bars = ply_mux::stack_bars(&tree, rect(&l));
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].pane, a);
        assert_eq!(bars[0].rect.y, 0, "a is above b, so its bar is on top");

        // Cycle: a becomes active and focused; b's bar moves to the bottom.
        write_frame(&mut w, &ClientMsg::StackCycle { delta: -1 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.focused == a).await;
        let tree = ply_mux::from_wire(&l.tree);
        let bars = ply_mux::stack_bars(&tree, rect(&l));
        assert_eq!(bars[0].pane, b);
        assert_eq!(bars[0].rect.y, l.rows - 1);

        // Focusing a stacked pane (as a click on its bar does) activates it.
        write_frame(&mut w, &ClientMsg::FocusPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.focused == b).await;
        assert_eq!(ply_mux::from_wire(&l.tree).layout(rect(&l))[0].0, b);

        // A new stacked shell joins the stack; unstacking splits it out.
        write_frame(&mut w, &ClientMsg::NewStackedPane)
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 3
        })
        .await;
        let c = l.focused;
        assert_eq!(
            ply_mux::from_wire(&l.tree)
                .stack_of(c)
                .map(|(p, _)| p.len()),
            Some(3)
        );
        write_frame(&mut w, &ClientMsg::StackPane { pane: c })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::from_wire(&l.tree).layout(rect(l)).len() == 2
        })
        .await;
        assert!(ply_mux::from_wire(&l.tree).stack_of(c).is_none());
        assert_eq!(l.focused, c);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("timed out");

    // Stacks survive a daemon restart.
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(10), async {
        let (_r, _w, l) = attach(&sock, "s").await;
        let tree = ply_mux::from_wire(&l.tree);
        assert_eq!(ply_mux::leaves(&tree).len(), 3);
        assert_eq!(
            ply_mux::stack_bars(&tree, ply_mux::Rect::new(0, 0, l.cols, l.rows)).len(),
            1,
            "the two-pane stack is restored"
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("restart phase timed out");
}

#[tokio::test]
async fn layout_presets_rearrange_tiles() {
    use ply_protocol::LayoutPreset;
    let tmp = short_tempdir("wl");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l0) = attach(&sock, "l").await;
        let a = l0.focused;
        for _ in 0..2 {
            write_frame(
                &mut w,
                &ClientMsg::SplitPane {
                    from: a,
                    dir: SplitDir::Horizontal,
                    cmd: None,
                    env: vec![],
                },
            )
            .await
            .unwrap();
        }
        wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 3
        })
        .await;
        let rects = |l: &LayoutSnapshot| {
            ply_mux::from_wire(&l.tree).layout(ply_mux::Rect::new(0, 0, l.cols, l.rows))
        };

        write_frame(
            &mut w,
            &ClientMsg::ApplyLayout {
                preset: Some(LayoutPreset::EvenHorizontal),
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            rects(l).iter().all(|(_, r)| r.y == 0 && r.h == l.rows)
        })
        .await;
        let ws: Vec<u16> = rects(&l).iter().map(|(_, r)| r.w).collect();
        assert!(
            ws.iter().all(|w| (*w as i32 - ws[0] as i32).abs() <= 1),
            "{ws:?}"
        );

        // `next` from even-horizontal is even-vertical: everything stacked.
        write_frame(&mut w, &ClientMsg::ApplyLayout { preset: None })
            .await
            .unwrap();
        wait_layout(&mut r, |l| {
            rects(l).iter().all(|(_, r)| r.x == 0 && r.w == l.cols)
        })
        .await;

        // main-vertical puts the focused pane on the left, full height.
        let focused = l.focused;
        write_frame(
            &mut w,
            &ClientMsg::ApplyLayout {
                preset: Some(LayoutPreset::MainVertical),
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            rects(l)
                .iter()
                .any(|(id, r)| *id == focused && r.x == 0 && r.h == l.rows && r.w > l.cols / 2)
        })
        .await;
        assert_eq!(rects(&l).len(), 3);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

#[tokio::test]
async fn windows_survive_daemon_restart() {
    let tmp = short_tempdir("wc");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, _) = attach(&sock, "p").await;
        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        wait_layout(&mut r, |l| l.windows.len() == 2).await;
        write_frame(
            &mut w,
            &ClientMsg::RenameWindow {
                index: Some(0),
                name: "main".into(),
            },
        )
        .await
        .unwrap();
        wait_layout(&mut r, |l| l.windows[0].name == "main").await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("round 1 timed out");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(10), async {
        let (_r, _w, l) = attach(&sock, "p").await;
        assert_eq!(l.windows.len(), 2, "both windows restored");
        assert_eq!(l.windows[0].name, "main");
        assert_eq!(l.active, 1, "active window restored");
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("round 2 timed out");
}

// A zoomed window renders exactly one pane, so focusing a neighbour has to
// drag the zoom along — otherwise the old pane stays on screen while the
// keystrokes go somewhere invisible. This is what makes ⌘z then ⌘n walk the
// tab's panes one full-screen at a time.
#[tokio::test]
async fn zoom_follows_focus() {
    let tmp = short_tempdir("zf");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(30), async {
        let (mut r, mut w, l0) = attach(&sock, "zf").await;
        let a = l0.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: a,
                dir: SplitDir::Vertical,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.tree)).len() == 2
        })
        .await;
        let b = l.focused;
        assert_ne!(a, b);

        // Zoom b, then focus a: the zoom must move to a, not stay on b.
        write_frame(&mut w, &ClientMsg::ToggleZoom { pane: None })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.windows[0].zoomed == Some(b)).await;
        write_frame(&mut w, &ClientMsg::FocusPane { pane: a })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.focused == a).await;
        assert_eq!(
            l.windows[0].zoomed,
            Some(a),
            "zoom should follow focus onto the newly focused pane"
        );

        // Unzooming still clears it outright rather than re-pinning.
        write_frame(&mut w, &ClientMsg::ToggleZoom { pane: None })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].zoomed.is_none()).await;
        assert_eq!(l.focused, a, "unzoom leaves focus where it was");

        // With no zoom set, focus changes must not invent one.
        write_frame(&mut w, &ClientMsg::FocusPane { pane: b })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.focused == b).await;
        assert_eq!(l.windows[0].zoomed, None, "focus alone never zooms");
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

fn leaf_count(t: &ply_protocol::TreeNode) -> usize {
    match t {
        ply_protocol::TreeNode::Leaf(_) => 1,
        ply_protocol::TreeNode::Split { a, b, .. } => leaf_count(a) + leaf_count(b),
        ply_protocol::TreeNode::Stack { panes, .. } => panes.len(),
    }
}

/// Hello, then ListSessions, without ever attaching.
async fn list_sessions(sock: &std::path::Path) -> Vec<ply_protocol::SessionInfo> {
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
    write_frame(&mut w, &ClientMsg::ListSessions).await.unwrap();
    loop {
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Sessions(list) => return list,
            _ => continue,
        }
    }
}

/// The picker builds its session → tab → pane tree out of `ListSessions`.
/// A session that exists only on disk has to describe itself from its saved
/// layout — reported as zero panes and no tabs, it reads in the picker as
/// "my tabs are gone", and they only reappear once you attach.
#[tokio::test]
async fn list_sessions_reports_tabs_of_a_detached_session() {
    let tmp = short_tempdir("ld");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, l) = attach(&sock, "d").await;
        // Two tabs, and a split in the second so the pane count is not
        // just the tab count.
        write_frame(&mut w, &ClientMsg::NewWindow).await.unwrap();
        wait_layout(&mut r, |l| l.windows.len() == 2).await;
        let focused = l.focused;
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: focused,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();
        wait_layout(&mut r, |l| {
            l.windows.iter().map(|w| leaf_count(&w.tree)).sum::<usize>() == 3
        })
        .await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("setup timed out");
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Fresh daemon, nobody attached: the session exists only on disk.
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(10), async {
        let list = list_sessions(&sock).await;
        let d = list
            .iter()
            .find(|s| s.name == "d")
            .expect("saved session is listed");
        assert!(!d.attached, "nobody is attached to it");
        assert_eq!(d.windows.len(), 2, "both tabs described while detached");
        assert_eq!(d.pane_count, 3, "pane count spans every tab");
        assert_eq!(
            d.windows.iter().map(|w| w.panes.len()).sum::<usize>(),
            3,
            "each tab lists its own panes"
        );
        assert!(
            d.windows.iter().filter(|w| w.active).count() <= 1,
            "at most one tab is marked active"
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("list timed out");
}
