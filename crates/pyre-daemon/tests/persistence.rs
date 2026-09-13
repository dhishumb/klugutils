// End-to-end persistence test:
//   1. Spawn pyred with a fresh state dir.
//   2. Attach to session "p", split, wait for Layout(2 leaves).
//   3. Kill the daemon.
//   4. Spawn pyred again with the SAME state dir.
//   5. Attach to "p" — server should return Attached with a 2-leaf layout.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use pyre_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, SplitDir, TreeNode, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    let mut p = std::env::current_exe().unwrap();
    p.pop();
    p.pop();
    p.push("pyred");
    p
}

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}p", std::process::id()))
}

fn count_leaves(tree: &TreeNode) -> usize {
    match tree {
        TreeNode::Leaf(_) => 1,
        TreeNode::Split { a, b, .. } => count_leaves(a) + count_leaves(b),
        TreeNode::Stack { panes, .. } => panes.len(),
    }
}

fn spawn_daemon(tmp: &std::path::Path) -> Child {
    Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PYRE_STATE_DIR", tmp)
        .env_remove("HOME")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pyred")
}

async fn wait_for_socket(sock: &std::path::Path) {
    // Poll by actually connecting — the socket *file* may exist as a stale
    // entry from a previous daemon while the replacement is still binding.
    for _ in 0..100 {
        if sock.exists()
            && let Ok(s) = UnixStream::connect(sock).await
        {
            drop(s);
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("socket never became reachable at {sock:?}");
}

async fn handshake_and_attach(
    sock: &std::path::Path,
    session: &str,
) -> (
    tokio::net::unix::OwnedReadHalf,
    tokio::net::unix::OwnedWriteHalf,
    ServerMsg,
) {
    let stream = UnixStream::connect(sock).await.expect("connect");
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
            session: session.into(),
            cols: 80,
            rows: 24,
        },
    )
    .await
    .unwrap();
    let attached = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
    (r, w, attached)
}

#[tokio::test]
async fn split_layout_survives_daemon_restart() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("pyre/sock");

    // --- Round 1: split, then exit.
    let mut daemon = spawn_daemon(&tmp);
    wait_for_socket(&sock).await;

    let res1 = timeout(Duration::from_secs(5), async {
        let (mut r, mut w, attached) = handshake_and_attach(&sock, "p").await;
        let pane0 = match attached {
            ServerMsg::Attached { layout, .. } => {
                assert_eq!(count_leaves(&layout.tree), 1);
                layout.focused
            }
            other => panic!("expected Attached, got {other:?}"),
        };
        // Drain initial PaneReplay.
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();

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
        for _ in 0..50 {
            if let Ok(Ok(msg)) = timeout(
                Duration::from_millis(250),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
                && let ServerMsg::Layout(snap) = msg
            {
                assert_eq!(count_leaves(&snap.tree), 2);
                return;
            }
        }
        panic!("no Layout with 2 leaves seen");
    })
    .await;
    res1.expect("round 1 timed out");

    let _ = daemon.kill();
    let _ = daemon.wait();

    // The socket should disappear (or at least be stale). Wait a beat.
    tokio::time::sleep(Duration::from_millis(100)).await;

    // --- Round 2: reattach to the SAME session name.
    let mut daemon2 = spawn_daemon(&tmp);
    wait_for_socket(&sock).await;

    let res2 = timeout(Duration::from_secs(5), async {
        let (_r, _w, attached) = handshake_and_attach(&sock, "p").await;
        match attached {
            ServerMsg::Attached { layout, .. } => {
                assert_eq!(
                    count_leaves(&layout.tree),
                    2,
                    "expected 2 leaves restored from disk, got tree {:?}",
                    layout.tree
                );
            }
            other => panic!("expected Attached, got {other:?}"),
        }
    })
    .await;

    let _ = daemon2.kill();
    let _ = daemon2.wait();
    let _ = std::fs::remove_dir_all(&tmp);

    res2.expect("round 2 timed out");
}
