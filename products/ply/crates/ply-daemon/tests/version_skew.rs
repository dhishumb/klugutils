// A client from a different release must be told so, and the daemon must
// get out of its way (exit) so the client can spawn a matching one. A
// client with a different *protocol* number is refused outright.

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

fn short_tempdir(tag: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()))
}

async fn spawn_daemon(tmp: &std::path::Path) -> (std::process::Child, std::path::PathBuf) {
    let _ = std::fs::remove_dir_all(tmp);
    std::fs::create_dir_all(tmp).unwrap();
    let child = Command::new(bin_path())
        .env("XDG_RUNTIME_DIR", tmp)
        .env("PLY_STATE_DIR", tmp)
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

#[tokio::test]
async fn release_mismatch_replies_and_daemon_exits() {
    let tmp = short_tempdir("v");
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let reply = timeout(Duration::from_secs(5), async {
        let stream = UnixStream::connect(&sock).await.unwrap();
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: "0.0.0-test".into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await
        .unwrap();
        read_frame::<_, ServerMsg>(&mut r).await.unwrap()
    })
    .await
    .expect("handshake timed out");

    match reply {
        ServerMsg::VersionMismatch { daemon, client } => {
            assert_eq!(client, "0.0.0-test");
            assert!(!daemon.is_empty());
        }
        other => panic!("expected VersionMismatch, got {other:?}"),
    }

    // The daemon steps aside on its own.
    let mut exited = false;
    for _ in 0..100 {
        if let Ok(Some(_)) = child.try_wait() {
            exited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !exited {
        let _ = child.kill();
    }
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(exited, "daemon did not exit after version mismatch");
}

#[tokio::test]
async fn protocol_mismatch_is_refused() {
    let tmp = short_tempdir("w");
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let reply = timeout(Duration::from_secs(5), async {
        let stream = UnixStream::connect(&sock).await.unwrap();
        let (mut r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION + 1000,
            }),
        )
        .await
        .unwrap();
        read_frame::<_, ServerMsg>(&mut r).await.unwrap()
    })
    .await
    .expect("handshake timed out");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        matches!(reply, ServerMsg::Error(ref e) if e.contains("incompatible protocol")),
        "got {reply:?}"
    );
    // The release it runs, for a window that wants to follow it.
    let want = format!("(plyd {})", env!("CARGO_PKG_VERSION"));
    assert!(
        matches!(reply, ServerMsg::Error(ref e) if e.ends_with(&want)),
        "got {reply:?}"
    );
}
