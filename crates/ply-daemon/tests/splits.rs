// Verifies that SplitPane creates a new pane and broadcasts a Layout event
// containing both panes in a Split tree.

use std::process::{Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, SplitDir, TreeNode, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}s", std::process::id()))
}

fn count_leaves(tree: &TreeNode) -> usize {
    match tree {
        TreeNode::Leaf(_) => 1,
        TreeNode::Split { a, b, .. } => count_leaves(a) + count_leaves(b),
        TreeNode::Stack { panes, .. } => panes.len(),
    }
}

#[tokio::test]
async fn split_pane_emits_layout_with_two_leaves() {
    let bin = bin_path();
    assert!(bin.exists(), "plyd not built at {bin:?}");

    let tmp = short_tempdir();
    std::fs::create_dir_all(&tmp).unwrap();

    let mut child = Command::new(&bin)
        .env("XDG_RUNTIME_DIR", &tmp)
        .env("PLY_STATE_DIR", &tmp)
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
    assert!(sock.exists(), "socket missing at {sock:?}");

    let res = timeout(Duration::from_secs(5), async move {
        let stream = UnixStream::connect(&sock).await.expect("connect");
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
        let _server_hello = read_frame::<_, ServerMsg>(&mut r).await.unwrap();

        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "split-test".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        let pane0 = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { layout, .. } => {
                assert_eq!(count_leaves(&layout.tree), 1);
                layout.focused
            }
            other => panic!("expected Attached, got {other:?}"),
        };
        // Drain the initial PaneResized + PaneReplay.
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();

        // Ask for a vertical split (side-by-side).
        write_frame(
            &mut w,
            &ClientMsg::SplitPane {
                from: pane0,
                dir: SplitDir::Vertical,
                cmd: None,
                env: Vec::new(),
            },
        )
        .await
        .unwrap();

        // The daemon will now broadcast: a Layout for the new tree (caused by
        // the split itself) and possibly a flurry of PaneOutput as the new
        // shell prints its prompt. Find the first Layout.
        for _ in 0..40 {
            if let Ok(Ok(msg)) = timeout(
                Duration::from_millis(250),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
                && let ServerMsg::Layout(snap) = msg
            {
                assert_eq!(count_leaves(&snap.tree), 2);
                // The new pane should be focused.
                assert_ne!(snap.focused, pane0);
                return;
            }
        }
        panic!("never received a Layout with two leaves");
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("test timed out");
}
