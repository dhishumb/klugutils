// End-to-end smoke test: spawn the pyred binary, connect, handshake, attach,
// send input through a shell, and confirm output comes back.

use std::process::{Command, Stdio};
use std::time::Duration;

use pyre_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    let mut p = std::env::current_exe().unwrap();
    p.pop(); // /deps
    p.pop(); // /debug
    p.push("pyred");
    p
}

#[tokio::test]
async fn daemon_handshake_attach_and_echo() {
    let bin = bin_path();
    assert!(bin.exists(), "pyred not built at {bin:?}");

    // Isolate this test's daemon socket so it doesn't collide with a running
    // pyred or another test.
    let tmp = tempdir_like("pyre-test-handshake");
    std::fs::create_dir_all(&tmp).unwrap();

    let mut child = Command::new(&bin)
        .env("XDG_RUNTIME_DIR", &tmp)
        .env("PYRE_STATE_DIR", &tmp)
        .env_remove("HOME") // keep the daemon from falling back to ~/.pyre/run/sock
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn pyred");

    let sock = tmp.join("pyre/sock");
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
                // Drain the PaneReplay frame the daemon sends right after Attached.
                let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
                // Send an obvious command and look for the echo.
                write_frame(
                    &mut w,
                    &ClientMsg::SendInput {
                        pane,
                        bytes: b"echo PYRE_OK\n".to_vec(),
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
                        if seen.windows(7).any(|w| w == b"PYRE_OK") {
                            return;
                        }
                    }
                }
                panic!("never saw PYRE_OK in {} bytes", seen.len());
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
    // $tmp/pyre/sock, so we keep $tmp short: /tmp/p<pid hex>.

    std::path::PathBuf::from(format!("/tmp/p{:x}", std::process::id()))
}
