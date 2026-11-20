// Attaching to a live session gets a clean re-render of the screen (from
// the daemon's own terminal state), and a restarted session re-renders the
// same way rather than replaying raw output.
//
// Whether the *scrollback* comes back across a restart is
// `scrollback_survives_daemon_restart` in persistence.rs; this test is
// about the shape of what a client receives, not how much of it there is.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}s", std::process::id()))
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

/// Hello + Attach; returns the halves, the focused pane, and the replay
/// bytes that arrived with the attach.
async fn attach(
    sock: &std::path::Path,
    name: &str,
) -> (OwnedReadHalf, OwnedWriteHalf, ply_protocol::PaneId, Vec<u8>) {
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
    let pane = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => layout.focused,
        other => panic!("expected Attached, got {other:?}"),
    };
    // One PaneResized + PaneReplay per pane follows Attached.
    let mut replay = Vec::new();
    for _ in 0..2 {
        match timeout(Duration::from_secs(2), read_frame::<_, ServerMsg>(&mut r)).await {
            Ok(Ok(ServerMsg::PaneReplay { bytes, .. })) => {
                replay = bytes;
                break;
            }
            Ok(Ok(ServerMsg::PaneResized { .. })) => {}
            _ => break,
        }
    }
    (r, w, pane, replay)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[tokio::test]
async fn attach_gets_rendered_screen_and_restart_re_renders() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let res = timeout(Duration::from_secs(20), async {
        let (mut r, mut w, pane, _first) = attach(&sock, "sb").await;
        // Echo a marker and wait until the shell has printed it.
        write_frame(
            &mut w,
            &ClientMsg::SendInput {
                pane,
                bytes: b"echo PLY_MARKER_42\n".to_vec(),
            },
        )
        .await
        .unwrap();
        let mut seen = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut acc: Vec<u8> = Vec::new();
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(ServerMsg::PaneOutput { bytes, .. })) = timeout(
                Duration::from_millis(200),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            {
                acc.extend_from_slice(&bytes);
                // The echoed command line also contains the marker; wait for
                // the *output* line, which the shell prints after a newline.
                if acc.windows(13).filter(|w| w == b"PLY_MARKER_42").count() >= 2 {
                    seen = true;
                    break;
                }
            }
        }
        assert!(seen, "shell never echoed the marker");

        // A second client attaching gets the rendered screen, marker included.
        let (_r2, _w2, pane2, replay) = attach(&sock, "sb").await;
        assert_eq!(pane2, pane);
        assert!(
            contains(&replay, b"PLY_MARKER_42"),
            "replay lacks marker: {:?}",
            String::from_utf8_lossy(&replay)
        );
        // It is a re-render, not raw output: starts with a full reset.
        assert!(replay.starts_with(b"\x1bc"), "replay is not a state dump");
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    res.expect("live attach phase timed out");

    // Restart the daemon. Whatever the restored pane shows, the client must
    // get it the same way as a live attach: a re-render of the daemon's own
    // terminal state, never raw PTY bytes it could start parsing halfway
    // through an escape sequence.
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(10), async {
        let (_r, _w, _pane, replay) = attach(&sock, "sb").await;
        assert!(
            replay.starts_with(b"\x1bc"),
            "restored replay is not a state dump: {:?}",
            String::from_utf8_lossy(&replay)
        );
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("restart phase timed out");
}
