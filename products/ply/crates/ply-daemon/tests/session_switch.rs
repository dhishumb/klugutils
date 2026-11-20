// Verifies that a client can switch sessions over a single connection by
// sending a second `Attach`. The daemon should swap the attached session
// and respond with a fresh Attached frame whose focused pane differs.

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
    std::path::PathBuf::from(format!("/tmp/p{:x}sw", std::process::id()))
}

#[tokio::test]
async fn attach_switches_session_on_existing_connection() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let mut child = Command::new(bin_path())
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
    assert!(sock.exists());

    let res = timeout(Duration::from_secs(5), async move {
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

        // Attach to "alpha".
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "alpha".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        let alpha_pane = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { layout, .. } => layout.focused,
            other => panic!("expected Attached, got {other:?}"),
        };
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap(); // PaneResized
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap(); // PaneReplay

        // Now switch to "beta" over the same connection.
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "beta".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();

        // Skip any straggler frames from session alpha and find the new Attached.
        for _ in 0..40 {
            if let Ok(Ok(msg)) = timeout(
                Duration::from_millis(250),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
                && let ServerMsg::Attached { layout, .. } = msg
            {
                assert_ne!(
                    layout.focused, alpha_pane,
                    "beta should have a different pane id from alpha"
                );
                return;
            }
        }
        panic!("never saw Attached for beta");
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("test timed out");
}
