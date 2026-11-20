// dwm-style master tiling: `layout master` keeps a tab in master shape
// through splits, promotes, closes and floats, `masters +` widens the
// master column (dwm's nmaster), the flag and the count survive a
// daemon restart, `[layout]` in the config picks where a new pane
// lands, tabs tile this way by default, and a layout saved before that
// default is converted once when the daemon comes up on it.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutPreset, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir,
    TreeNode, WindowSnapshot, read_frame, write_frame,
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

/// A daemon on plyterm's defaults: `PLY_CONFIG` points at a file that
/// isn't there, so neither `$HOME` nor `/tmp` can lend it one.
async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    let none = tmp.join("no-config.toml");
    spawn_daemon_with(tmp, &[("PLY_CONFIG", none.as_path())]).await
}

/// A daemon reading `[layout]` lines from a config in `tmp`.
async fn spawn_daemon_layout(tmp: &std::path::Path, layout: &str) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
    let cfg = tmp.join("config.toml");
    std::fs::write(&cfg, format!("[layout]\n{layout}\n")).unwrap();
    spawn_daemon_with(tmp, &[("PLY_CONFIG", cfg.as_path())]).await
}

/// `extra` is more environment for the daemon (a `PLY_CONFIG`, say).
async fn spawn_daemon_with(
    tmp: &std::path::Path,
    extra: &[(&str, &std::path::Path)],
) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
    let child = Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
        .env("PLY_NO_RC", "1")
        .envs(extra.iter().copied())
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
            cols: 100,
            rows: 30,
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
    let mut last = None;
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::Layout(l))) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
        {
            if pred(&l) {
                return l;
            }
            last = Some(l);
        }
    }
    panic!("no matching Layout within 5 s; last: {last:?}");
}

fn leaves(t: &TreeNode) -> Vec<PaneId> {
    match t {
        TreeNode::Leaf(id) => vec![*id],
        TreeNode::Split { a, b, .. } => {
            let mut v = leaves(a);
            v.extend(leaves(b));
            v
        }
        TreeNode::Stack { panes, .. } => panes.clone(),
    }
}

/// dwm's tile with `n` masters: a vertical root whose left side is a
/// column of exactly `n` leaves and whose right side is a column of the
/// rest — or one column when there are no more than `n` leaves. A
/// column is a chain of horizontal splits of leaves.
fn master_shaped(t: &TreeNode, n: usize) -> bool {
    fn column(t: &TreeNode) -> Option<usize> {
        match t {
            TreeNode::Split {
                dir: SplitDir::Horizontal,
                a,
                b,
                ..
            } if matches!(**a, TreeNode::Leaf(_)) => column(b).map(|k| k + 1),
            TreeNode::Leaf(_) => Some(1),
            _ => None,
        }
    }
    match t {
        TreeNode::Split {
            dir: SplitDir::Vertical,
            a,
            b,
            ..
        } => column(a) == Some(n) && column(b).is_some(),
        t => column(t).is_some_and(|k| k <= n),
    }
}

fn master_of(l: &LayoutSnapshot) -> PaneId {
    leaves(&l.tree)[0]
}

async fn split(w: &mut OwnedWriteHalf, from: PaneId, dir: SplitDir) {
    write_frame(
        w,
        &ClientMsg::SplitPane {
            from,
            dir,
            cmd: None,
            env: Vec::new(),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn master_layout_tiles_like_dwm_and_persists() {
    let tmp = short_tempdir("dw");
    let _ = std::fs::remove_dir_all(&tmp);
    // Manual tiling, so the tab can be driven out of shape first.
    let (mut child, sock) =
        spawn_daemon_layout(&tmp, "tiling = \"manual\"\nnew_pane = \"master\"").await;
    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, l0) = attach(&sock, "m").await;
        let p0 = l0.focused;
        assert!(
            !l0.windows[0].master,
            "[layout] tiling = manual not applied"
        );

        // p0 | (p1 | p2): a shape the master layout would not produce.
        split(&mut w, p0, SplitDir::Vertical).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 2).await;
        let p1 = l.focused;
        split(&mut w, p1, SplitDir::Vertical).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        let p2 = l.focused;
        assert!(!master_shaped(&l.tree, 1));

        // Toggle on: the focused pane leads, the rest keep their order.
        write_frame(
            &mut w,
            &ClientMsg::ApplyLayout {
                preset: Some(LayoutPreset::Master),
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].master).await;
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);
        assert_eq!(leaves(&l.tree), vec![p2, p0, p1]);
        assert_eq!(l.focused, p2);

        // A split from a stack pane makes the new pane the master: this
        // daemon runs with `new_pane = "master"`, dwm's attach.
        split(&mut w, p0, SplitDir::Horizontal).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 4).await;
        let p3 = l.focused;
        assert_eq!(master_of(&l), p3);
        assert_eq!(leaves(&l.tree), vec![p3, p2, p0, p1]);
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);

        // Promote from the stack: it leads, the others shift down.
        write_frame(&mut w, &ClientMsg::PromotePane { pane: p0 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| master_of(l) == p0).await;
        assert_eq!(leaves(&l.tree), vec![p0, p3, p2, p1]);
        assert_eq!(l.focused, p0);
        // Promote the master itself: the next in line takes over.
        write_frame(&mut w, &ClientMsg::PromotePane { pane: p0 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| master_of(l) == p3).await;
        assert_eq!(leaves(&l.tree), vec![p3, p0, p2, p1]);

        // Closing the master closes the gap: the next pane is the master
        // and the shape holds.
        write_frame(&mut w, &ClientMsg::ClosePane { pane: p3 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        assert_eq!(leaves(&l.tree), vec![p0, p2, p1]);
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);

        // Float a stack pane (frozen out of the tiling), then embed it
        // again: it comes back as the master, like any arrival.
        write_frame(&mut w, &ClientMsg::FloatPane { pane: p2 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 2).await;
        assert_eq!(leaves(&l.tree), vec![p0, p1]);
        assert_eq!(l.windows[0].floating.len(), 1);
        assert!(master_shaped(&l.tree, 1));
        write_frame(&mut w, &ClientMsg::FloatPane { pane: p2 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        assert_eq!(leaves(&l.tree), vec![p2, p0, p1]);
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);

        // A one-shot preset turns the mode off; toggling brings it back.
        write_frame(
            &mut w,
            &ClientMsg::ApplyLayout {
                preset: Some(LayoutPreset::EvenHorizontal),
            },
        )
        .await
        .unwrap();
        wait_layout(&mut r, |l| !l.windows[0].master).await;
        write_frame(
            &mut w,
            &ClientMsg::ApplyLayout {
                preset: Some(LayoutPreset::Master),
            },
        )
        .await
        .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].master).await;
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);
        assert_eq!(l.windows[0].masters, 1);
        let order = leaves(&l.tree);

        // dwm's incnmaster: two masters share the left column, the one
        // pane left over is the stack; the order doesn't move.
        write_frame(&mut w, &ClientMsg::IncMasters { delta: 1 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].masters == 2).await;
        assert!(master_shaped(&l.tree, 2), "{:?}", l.tree);
        assert!(!master_shaped(&l.tree, 1), "{:?}", l.tree);
        assert_eq!(leaves(&l.tree), order);
        // Never below one.
        write_frame(&mut w, &ClientMsg::IncMasters { delta: -5 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| l.windows[0].masters == 1).await;
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);
        // Back to two for the restart below.
        write_frame(&mut w, &ClientMsg::IncMasters { delta: 1 })
            .await
            .unwrap();
        wait_layout(&mut r, |l| l.windows[0].masters == 2).await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("timed out");

    // Restart: the flag, the count and the shape come back from disk.
    let (mut child2, sock) = spawn_daemon_layout(&tmp, "tiling = \"manual\"").await;
    let res2 = timeout(Duration::from_secs(20), async {
        let (_r, _w, l) = attach(&sock, "m").await;
        assert!(l.windows[0].master, "master flag not persisted");
        assert_eq!(l.windows[0].masters, 2, "master count not persisted");
        assert!(master_shaped(&l.tree, 2), "{:?}", l.tree);
        // A restore hands out fresh ids, so only the shape carries over.
        assert_eq!(leaves(&l.tree).len(), 3);
    })
    .await;
    let _ = child2.kill();
    let _ = child2.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res2.expect("restart timed out");
}

/// A tab starts in dwm tiling with `[layout] masters` master panes;
/// The default `new_pane = "stack"` sends arrivals to the bottom of the
/// order, so the pane being worked in keeps its spot.
#[tokio::test]
async fn config_picks_where_new_panes_land() {
    let tmp = short_tempdir("dc");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon_layout(&tmp, "masters = 2").await;
    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, l0) = attach(&sock, "c").await;
        let p0 = l0.focused;
        assert!(l0.windows[0].master, "dwm tiling should be the default");
        assert_eq!(l0.windows[0].masters, 2, "[layout] masters not applied");

        // Two masters, two panes: one column, the new pane below.
        split(&mut w, p0, SplitDir::Vertical).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 2).await;
        let p1 = l.focused;
        assert_eq!(leaves(&l.tree), vec![p0, p1]);
        assert!(master_shaped(&l.tree, 2), "{:?}", l.tree);
        // The third goes to the stack; the masters stay where they were.
        split(&mut w, p0, SplitDir::Horizontal).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        let p2 = l.focused;
        assert_eq!(leaves(&l.tree), vec![p0, p1, p2]);
        assert!(master_shaped(&l.tree, 2), "{:?}", l.tree);
        // Promote still works on the order: p2 leads.
        write_frame(&mut w, &ClientMsg::PromotePane { pane: p2 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree)[0] == p2).await;
        assert_eq!(leaves(&l.tree), vec![p2, p0, p1]);
        assert!(master_shaped(&l.tree, 2), "{:?}", l.tree);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

/// The upgrade path: layouts a daemon saved before dwm tiling was the
/// default come up in it, once; a layout a current daemon saved with
/// the tiling off stays off.
#[tokio::test]
async fn old_layouts_are_converted_when_the_daemon_comes_up() {
    let tmp = short_tempdir("du");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // p1 | (p2 | p3): a shape dwm tiling would never produce.
    let tree = TreeNode::Split {
        dir: SplitDir::Vertical,
        ratio: 0.5,
        a: Box::new(TreeNode::Leaf(PaneId(1))),
        b: Box::new(TreeNode::Split {
            dir: SplitDir::Vertical,
            ratio: 0.5,
            a: Box::new(TreeNode::Leaf(PaneId(2))),
            b: Box::new(TreeNode::Leaf(PaneId(3))),
        }),
    };
    let window = |name: &str, master: bool| WindowSnapshot {
        name: name.into(),
        tree: tree.clone(),
        focused: PaneId(1),
        zoomed: None,
        sync: false,
        floating: Vec::new(),
        floating_visible: false,
        master,
        masters: 1,
    };
    // What a 2.3.0 daemon wrote: today's windows, no protocol stamp.
    #[derive(serde::Serialize)]
    struct LayoutSnapshotV15 {
        tree: TreeNode,
        focused: PaneId,
        cols: u16,
        rows: u16,
        pane_names: std::collections::HashMap<PaneId, String>,
        cwds: std::collections::HashMap<PaneId, String>,
        windows: Vec<WindowSnapshot>,
        active: usize,
    }
    let old = postcard::to_allocvec(&LayoutSnapshotV15 {
        tree: tree.clone(),
        focused: PaneId(1),
        cols: 100,
        rows: 30,
        pane_names: Default::default(),
        cwds: Default::default(),
        windows: vec![window("free", false), window("dwm", true)],
        active: 0,
    })
    .unwrap();
    // What this daemon writes for a tab with the tiling turned off.
    let kept = postcard::to_allocvec(&LayoutSnapshot {
        tree: tree.clone(),
        focused: PaneId(1),
        cols: 100,
        rows: 30,
        pane_names: Default::default(),
        cwds: Default::default(),
        windows: vec![window("off", false)],
        active: 0,
        protocol: PROTOCOL_VERSION,
    })
    .unwrap();
    {
        let db = redb::Database::create(tmp.join("state.redb")).unwrap();
        let txn = db.begin_write().unwrap();
        {
            let layouts = redb::TableDefinition::<&str, &[u8]>::new("layouts");
            let mut t = txn.open_table(layouts).unwrap();
            t.insert("u", old.as_slice()).unwrap();
            t.insert("k", kept.as_slice()).unwrap();
        }
        txn.commit().unwrap();
    }

    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(40), async {
        let (_r, _w, l) = attach(&sock, "u").await;
        assert_eq!(l.windows.len(), 2);
        assert!(l.windows.iter().all(|w| w.master), "{:?}", l.windows);
        assert!(master_shaped(&l.tree, 1), "{:?}", l.tree);
        assert_eq!(leaves(&l.tree).len(), 3);
        assert!(
            master_shaped(&l.windows[1].tree, 1),
            "{:?}",
            l.windows[1].tree
        );

        let (_r, _w, l) = attach(&sock, "k").await;
        assert!(!l.windows[0].master, "a deliberate off was converted");
        assert!(!master_shaped(&l.tree, 1), "{:?}", l.tree);
        assert_eq!(leaves(&l.tree).len(), 3);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}
