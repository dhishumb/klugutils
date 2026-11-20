// Verifies that telling the shell to exit causes the daemon to broadcast a
// PaneExit event.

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

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}e", std::process::id()))
}

#[tokio::test]
async fn shell_exit_emits_pane_exit() {
    let bin = bin_path();
    assert!(bin.exists(), "plyd not built at {bin:?}");

    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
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
    assert!(sock.exists(), "socket missing");

    // 20 s total: under a parallel `cargo test` the shell's own startup
    // (rc files, brew shellenv) can take several seconds before `exit`
    // is even read.
    let res = timeout(Duration::from_secs(20), async move {
        let stream = UnixStream::connect(&sock).await.unwrap();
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
                session: "exit".into(),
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
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap(); // initial PaneResized
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap(); // initial PaneReplay

        // Tell the shell to exit.
        write_frame(
            &mut w,
            &ClientMsg::SendInput {
                pane,
                bytes: b"exit\n".to_vec(),
            },
        )
        .await
        .unwrap();

        // Look for PaneExit among the stream of frames. Poll on wall
        // time, not iteration count — each iteration can return early
        // with an unrelated frame.
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(msg)) = timeout(
                Duration::from_millis(100),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
                && let ServerMsg::PaneExit { pane: p, .. } = msg
            {
                assert_eq!(p, pane);
                return;
            }
        }
        panic!("never saw PaneExit");
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("test timed out");
}
