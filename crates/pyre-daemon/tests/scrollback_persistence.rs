// End-to-end test that daemon-restart preserves scrollback for restored
// sessions (the v0.1.2 behavior):
//   1. Spawn pyred, attach to "sb", run `echo PYRE_MARKER_42`.
//   2. Wait long enough that the periodic flush has saved replay bytes.
//   3. Kill the daemon (don't gracefully detach) so the shell process dies.
//   4. Spawn pyred again with the same state dir — the session layout is
//      restored, AND `recreate_from_saved` primes each new pane's replay
//      from the disk-persisted bytes (with a `\e[?1049l` prelude and a
//      dim "[restored from previous session]" separator).
//   5. Reattach to "sb" and check that the PaneReplay frame DOES contain
//      "PYRE_MARKER_42" — re-opening pyre should bring the previous
//      output back above the new prompt.
//
// Pre-v0.1.2 this test asserted the *opposite* (replay bytes were
// discarded as "random data on startup"). v0.1.2's CHANGELOG flipped
// the behavior; this test was updated to match when the CI workflow
// landed.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use pyre_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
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
    std::path::PathBuf::from(format!("/tmp/p{:x}b", std::process::id()))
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
    for _ in 0..100 {
        if sock.exists() && UnixStream::connect(sock).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("socket never became reachable at {sock:?}");
}

async fn hello_and_attach(
    sock: &std::path::Path,
    session: &str,
) -> (
    tokio::net::unix::OwnedReadHalf,
    tokio::net::unix::OwnedWriteHalf,
    pyre_protocol::PaneId,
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
    let pane = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => layout.focused,
        other => panic!("expected Attached, got {other:?}"),
    };
    (r, w, pane)
}

#[tokio::test]
async fn scrollback_restored_after_daemon_restart() {
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("pyre/sock");

    // --- Round 1: attach, write marker, wait for flush.
    let mut daemon = spawn_daemon(&tmp);
    wait_for_socket(&sock).await;

    timeout(Duration::from_secs(8), async {
        let (mut r, mut w, pane) = hello_and_attach(&sock, "sb").await;
        // Drain initial PaneReplay.
        let _ = read_frame::<_, ServerMsg>(&mut r).await.unwrap();

        write_frame(
            &mut w,
            &ClientMsg::SendInput {
                pane,
                bytes: b"echo PYRE_MARKER_42\n".to_vec(),
            },
        )
        .await
        .unwrap();

        // Read frames until we see the marker echo from the shell.
        let mut accum: Vec<u8> = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(ServerMsg::PaneOutput { bytes, .. })) = timeout(
                Duration::from_millis(200),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            {
                accum.extend_from_slice(&bytes);
                if accum
                    .windows(b"PYRE_MARKER_42".len())
                    .any(|w| w == b"PYRE_MARKER_42")
                {
                    break;
                }
            }
        }
        assert!(
            accum
                .windows(b"PYRE_MARKER_42".len())
                .any(|w| w == b"PYRE_MARKER_42"),
            "marker not observed live before kill"
        );
    })
    .await
    .expect("round 1 timed out");

    // Wait > flush interval (2s).
    tokio::time::sleep(Duration::from_millis(2400)).await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    tokio::time::sleep(Duration::from_millis(150)).await;

    // --- Round 2: reattach to same name and verify PaneReplay carries the marker.
    let mut daemon2 = spawn_daemon(&tmp);
    wait_for_socket(&sock).await;

    // Drain everything the restored session emits during the first second
    // post-attach. PaneReplay should carry the previously-saved bytes
    // (primed by `recreate_from_saved` with the `\e[?1049l` prelude and
    // restore separator), so we expect to see `PYRE_MARKER_42` again.
    let saw_marker = timeout(Duration::from_secs(3), async {
        let (mut r, _w, _pane) = hello_and_attach(&sock, "sb").await;
        let mut accum: Vec<u8> = Vec::new();
        for _ in 0..20 {
            if let Ok(Ok(
                ServerMsg::PaneReplay { bytes, .. } | ServerMsg::PaneOutput { bytes, .. },
            )) = timeout(
                Duration::from_millis(150),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            {
                accum.extend_from_slice(&bytes);
            }
        }
        accum
            .windows(b"PYRE_MARKER_42".len())
            .any(|w| w == b"PYRE_MARKER_42")
    })
    .await
    .expect("round 2 timed out");

    let _ = daemon2.kill();
    let _ = daemon2.wait();
    let _ = std::fs::remove_dir_all(&tmp);

    assert!(
        saw_marker,
        "PYRE_MARKER_42 did not survive a daemon restart — \
         `recreate_from_saved` is supposed to prime each restored pane's \
         replay from the on-disk bytes so re-opening pyre brings the \
         previous output back above the fresh prompt (v0.1.2 behavior)."
    );
}
