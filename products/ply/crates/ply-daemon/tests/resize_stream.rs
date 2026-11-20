// A pane's size travels inside its output stream. The daemon resizes its
// own terminal and publishes `PaneResized` from the same critical section,
// so a client resizes its replica at the point the daemon did and the
// bytes on either side wrap the same way on both ends. The `Layout` that
// follows is computed when the client's pump reaches it — after any
// further resize — so it cannot be what sizes the replica. A replay is
// preceded by the size it was rendered for, for the same reason.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}rz", std::process::id()))
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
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
    assert!(sock.exists(), "socket missing");
    (child, sock)
}

async fn attach(sock: &std::path::Path) -> (OwnedReadHalf, OwnedWriteHalf, PaneId) {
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
            session: "rz".into(),
            cols: 80,
            rows: 24,
        },
    )
    .await
    .unwrap();
    let pane = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => layout.focused,
        other => panic!("expected Attached, got {other:?}"),
    };
    (r, w, pane)
}

async fn next(r: &mut OwnedReadHalf) -> ServerMsg {
    timeout(Duration::from_secs(5), read_frame::<_, ServerMsg>(r))
        .await
        .expect("timed out waiting for a frame")
        .expect("read frame")
}

#[tokio::test]
async fn pane_size_travels_in_the_output_stream() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, pane) = attach(&sock).await;

        // The replay that follows Attached is preceded by the size it
        // was rendered for.
        match next(&mut r).await {
            ServerMsg::PaneResized {
                pane: p,
                rows,
                cols,
            } => {
                assert_eq!(p, pane);
                assert_eq!((rows, cols), (24, 80));
            }
            other => panic!("expected PaneResized before the replay, got {other:?}"),
        }
        match next(&mut r).await {
            ServerMsg::PaneReplay { pane: p, .. } => assert_eq!(p, pane),
            other => panic!("expected PaneReplay, got {other:?}"),
        }

        // A window resize reaches the client as the pane's new size,
        // in-stream, before the layout that describes it.
        write_frame(&mut w, &ClientMsg::ResizeWindow { cols: 60, rows: 20 })
            .await
            .unwrap();
        let mut resized = false;
        loop {
            match next(&mut r).await {
                ServerMsg::PaneResized {
                    pane: p,
                    rows,
                    cols,
                } if p == pane => {
                    assert_eq!((rows, cols), (20, 60));
                    resized = true;
                }
                ServerMsg::Layout(l) if l.cols == 60 => {
                    assert!(
                        resized,
                        "Layout for the new size arrived before PaneResized"
                    );
                    break;
                }
                _ => {}
            }
        }
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}
