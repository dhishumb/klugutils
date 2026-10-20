// dwm-style master tiling: `layout master` keeps a tab in master shape
// through splits, promotes, closes and floats, and the flag survives a
// daemon restart.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutPreset, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir,
    TreeNode, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    let mut p = std::env::current_exe().unwrap();
    p.pop();
    p.pop();
    p.push("plyd");
    p
}

fn short_tempdir(tag: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()))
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

/// `master | (stack / stack / …)`: a vertical root whose left side is a
/// leaf and whose right side is only horizontal splits of leaves.
fn master_shaped(t: &TreeNode) -> bool {
    fn column(t: &TreeNode) -> bool {
        match t {
            TreeNode::Split {
                dir: SplitDir::Horizontal,
                a,
                b,
                ..
            } => matches!(**a, TreeNode::Leaf(_)) && column(b),
            TreeNode::Leaf(_) => true,
            _ => false,
        }
    }
    match t {
        TreeNode::Split {
            dir: SplitDir::Vertical,
            a,
            b,
            ..
        } => matches!(**a, TreeNode::Leaf(_)) && column(b),
        TreeNode::Leaf(_) => true,
        _ => false,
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
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(40), async {
        let (mut r, mut w, l0) = attach(&sock, "m").await;
        let p0 = l0.focused;
        assert!(!l0.windows[0].master);

        // p0 | (p1 | p2): a shape the master layout would not produce.
        split(&mut w, p0, SplitDir::Vertical).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 2).await;
        let p1 = l.focused;
        split(&mut w, p1, SplitDir::Vertical).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        let p2 = l.focused;
        assert!(!master_shaped(&l.tree));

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
        assert!(master_shaped(&l.tree), "{:?}", l.tree);
        assert_eq!(leaves(&l.tree), vec![p2, p0, p1]);
        assert_eq!(l.focused, p2);

        // A split from a stack pane makes the new pane the master.
        split(&mut w, p0, SplitDir::Horizontal).await;
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 4).await;
        let p3 = l.focused;
        assert_eq!(master_of(&l), p3);
        assert_eq!(leaves(&l.tree), vec![p3, p2, p0, p1]);
        assert!(master_shaped(&l.tree), "{:?}", l.tree);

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
        assert!(master_shaped(&l.tree), "{:?}", l.tree);

        // Float a stack pane (frozen out of the tiling), then embed it
        // again: it comes back as the master, like any arrival.
        write_frame(&mut w, &ClientMsg::FloatPane { pane: p2 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 2).await;
        assert_eq!(leaves(&l.tree), vec![p0, p1]);
        assert_eq!(l.windows[0].floating.len(), 1);
        assert!(master_shaped(&l.tree));
        write_frame(&mut w, &ClientMsg::FloatPane { pane: p2 })
            .await
            .unwrap();
        let l = wait_layout(&mut r, |l| leaves(&l.tree).len() == 3).await;
        assert_eq!(leaves(&l.tree), vec![p2, p0, p1]);
        assert!(master_shaped(&l.tree), "{:?}", l.tree);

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
        assert!(master_shaped(&l.tree), "{:?}", l.tree);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("timed out");

    // Restart: the flag and the shape come back from disk.
    let (mut child2, sock) = spawn_daemon(&tmp).await;
    let res2 = timeout(Duration::from_secs(20), async {
        let (_r, _w, l) = attach(&sock, "m").await;
        assert!(l.windows[0].master, "master flag not persisted");
        assert!(master_shaped(&l.tree), "{:?}", l.tree);
        // A restore hands out fresh ids, so only the shape carries over.
        assert_eq!(leaves(&l.tree).len(), 3);
    })
    .await;
    let _ = child2.kill();
    let _ = child2.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res2.expect("restart timed out");
}
