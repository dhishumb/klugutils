// End-to-end smoke test: spawn the plyd binary, connect, handshake, attach,
// send input through a shell, and confirm output comes back.

use std::process::{Command, Stdio};
use std::time::Duration;

use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

#[tokio::test]
async fn daemon_handshake_attach_and_echo() {
    let bin = bin_path();
    assert!(bin.exists(), "plyd not built at {bin:?}");

    // Isolate this test's daemon socket so it doesn't collide with a running
    // plyd or another test.
    let tmp = tempdir_like("ply-test-handshake");
    std::fs::create_dir_all(&tmp).unwrap();

    let mut child = Command::new(&bin)
        .env("XDG_RUNTIME_DIR", &tmp)
        .env("PLY_STATE_DIR", &tmp)
        .env_remove("HOME") // keep the daemon from falling back to ~/.ply/run/sock
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn plyd");

    let sock = tmp.join("ply/sock");
    for _ in 0..100 {
        if sock.exists() && UnixStream::connect(&sock).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(sock.exists(), "socket did not appear at {sock:?}");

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
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Hello(_) => {}
            other => panic!("unexpected: {other:?}"),
        }

        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "t".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { layout, .. } => {
                let pane = layout.focused;
                // Drain the PaneResized + PaneReplay frames the daemon
                // sends right after Attached.
                let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
                let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
                // Send an obvious command and look for the echo.
                write_frame(
                    &mut w,
                    &ClientMsg::SendInput {
                        pane,
                        bytes: b"echo PLY_OK\n".to_vec(),
                    },
                )
                .await
                .unwrap();
                let mut seen = Vec::new();
                for _ in 0..40 {
                    if let Ok(Ok(ServerMsg::PaneOutput { bytes, .. })) = timeout(
                        Duration::from_millis(250),
                        read_frame::<_, ServerMsg>(&mut r),
                    )
                    .await
                    {
                        seen.extend_from_slice(&bytes);
                        if seen.windows(6).any(|w| w == b"PLY_OK") {
                            return;
                        }
                    }
                }
                panic!("never saw PLY_OK in {} bytes", seen.len());
            }
            other => panic!("expected Attached, got {other:?}"),
        }
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("test timed out");
}

fn tempdir_like(_name: &str) -> std::path::PathBuf {
    // macOS caps Unix socket paths at ~104 bytes (SUN_LEN). The full path is
    // $tmp/ply/sock, so we keep $tmp short: /tmp/p<pid hex>.

    std::path::PathBuf::from(format!("/tmp/p{:x}", std::process::id()))
}
