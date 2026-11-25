// A window that dies while it is attaching must not stay counted. plyd
// sizes a session to the smallest window on it, so a dead one that is
// still counted keeps the live window at the dead one's size for the
// daemon's whole life (`ply ls`: "2 clients" with one window open).

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}dw", std::process::id()))
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    let child = Command::new(env!("CARGO_BIN_EXE_plyd"))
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

async fn hello(sock: &std::path::Path) -> UnixStream {
    let mut stream = UnixStream::connect(sock).await.unwrap();
    write_frame(
        &mut stream,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await
    .unwrap();
    let _ = read_frame::<_, ServerMsg>(&mut stream).await.unwrap();
    stream
}

/// (windows counted on "dw", its columns), asked on a fresh connection.
async fn counted(sock: &std::path::Path) -> (u32, u16) {
    let mut stream = hello(sock).await;
    write_frame(&mut stream, &ClientMsg::ListSessions)
        .await
        .unwrap();
    match read_frame::<_, ServerMsg>(&mut stream).await.unwrap() {
        ServerMsg::Sessions(all) => {
            let s = all.iter().find(|s| s.name == "dw").expect("session dw");
            (s.clients, s.cols)
        }
        other => panic!("expected Sessions, got {other:?}"),
    }
}

#[tokio::test]
async fn a_window_that_dies_while_attaching_is_not_counted() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut child, sock) = spawn_daemon(&tmp).await;

    let res = timeout(Duration::from_secs(20), async {
        // The live window, large.
        let mut live = hello(&sock).await;
        write_frame(
            &mut live,
            &ClientMsg::Attach {
                session: "dw".into(),
                cols: 200,
                rows: 50,
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut live).await.unwrap() {
            ServerMsg::Attached { layout, .. } => assert_eq!(layout.cols, 200),
            other => panic!("expected Attached, got {other:?}"),
        }

        // Small windows that ask to attach and are gone before plyd can
        // answer: its reply fails, which ends the connection's handler
        // by an error, not by the end of the stream.
        for _ in 0..20 {
            let mut dying = hello(&sock).await;
            write_frame(
                &mut dying,
                &ClientMsg::Attach {
                    session: "dw".into(),
                    cols: 60,
                    rows: 20,
                },
            )
            .await
            .unwrap();
            drop(dying);
        }

        // Only the live window is counted, at its own size.
        let mut seen = (0, 0);
        for _ in 0..50 {
            seen = counted(&sock).await;
            if seen == (1, 200) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(seen, (1, 200), "(windows counted, columns)");
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("test timed out");
}
