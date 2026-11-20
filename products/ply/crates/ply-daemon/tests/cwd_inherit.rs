// A split opens in the directory the source pane's shell is in, and the
// layout snapshot records each pane's cwd (so restores can respawn there).

use std::process::{Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, SplitDir, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

fn short_tempdir() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/tmp/p{:x}c", std::process::id()))
}

#[tokio::test]
async fn split_inherits_source_pane_cwd() {
    let bin = bin_path();
    assert!(bin.exists(), "plyd not built at {bin:?}");
    let tmp = short_tempdir();
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    // A directory the shell will `cd` into. /private/tmp on macOS is what
    // /tmp resolves to, so canonicalize for the comparison.
    let target = std::fs::canonicalize(&tmp).unwrap();

    let mut child = Command::new(&bin)
        .env("XDG_RUNTIME_DIR", &tmp)
        .env("PLY_STATE_DIR", &tmp)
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

    let res = timeout(Duration::from_secs(20), async {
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
                session: "cwd".into(),
                cols: 80,
                rows: 24,
            },
        )
        .await
        .unwrap();
        let first = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Attached { layout, .. } => layout.focused,
            other => panic!("expected Attached, got {other:?}"),
        };

        // Move the shell somewhere distinctive, then wait until the
        // daemon's snapshot reports it (the shell needs a moment to
        // start and run the command).
        let cmd = format!("cd '{}'\n", target.display());
        write_frame(
            &mut w,
            &ClientMsg::SendInput {
                pane: first,
                bytes: cmd.into_bytes(),
            },
        )
        .await
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut seen_new_pane_cwd: Option<String> = None;
        let mut split_sent = false;
        while std::time::Instant::now() < deadline {
            // Poke a layout event so we can observe the cwd map: a
            // no-op focus keeps the tree unchanged but re-snapshots.
            if !split_sent {
                write_frame(&mut w, &ClientMsg::FocusPane { pane: first })
                    .await
                    .unwrap();
            }
            let Ok(Ok(msg)) = timeout(
                Duration::from_millis(300),
                read_frame::<_, ServerMsg>(&mut r),
            )
            .await
            else {
                continue;
            };
            let ServerMsg::Layout(layout) = msg else {
                continue;
            };
            let first_cwd = layout.cwds.get(&first).cloned();
            if !split_sent {
                if first_cwd.as_deref() == Some(target.to_str().unwrap()) {
                    write_frame(
                        &mut w,
                        &ClientMsg::SplitPane {
                            from: first,
                            dir: SplitDir::Vertical,
                            cmd: None,
                            env: vec![],
                        },
                    )
                    .await
                    .unwrap();
                    split_sent = true;
                }
                continue;
            }
            let new_pane = layout.focused;
            if new_pane != first
                && let Some(c) = layout.cwds.get(&new_pane)
            {
                seen_new_pane_cwd = Some(c.clone());
                break;
            }
        }
        seen_new_pane_cwd
    })
    .await;

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);

    let got = res
        .expect("test timed out")
        .expect("never saw the new pane's cwd");
    assert_eq!(got, target.to_str().unwrap());
}
