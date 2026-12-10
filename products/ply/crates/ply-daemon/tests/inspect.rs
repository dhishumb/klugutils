// `ply inspect`: plyd answers with its own term's state for a pane and
// each attached window's replica of it, asked in the pane's own output
// stream. And plyd releases a synchronized update the program has held
// past the timeout, on its own tick, with no further output.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, PaneStateReport, ServerMsg, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

/// The scratch plyd and its folder, gone however the test ends: an
/// assertion that fails inside the test's future unwinds past any
/// cleanup written after it, and left the daemon running.
struct Scratch(Child, std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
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
    (child, sock)
}

async fn hello(sock: &std::path::Path) -> (OwnedReadHalf, OwnedWriteHalf) {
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
    (r, w)
}

/// A stand-in window: attaches, then answers every `InspectReplica` with
/// `lines`, reading (and dropping) everything else. Returns the pane, a
/// connection of its own to type through (`SendInputTo`), and the task.
async fn fake_window(
    sock: &std::path::Path,
    name: &str,
    lines: Vec<(String, String)>,
) -> (PaneId, OwnedWriteHalf, tokio::task::JoinHandle<()>) {
    let (mut r, mut w) = hello(sock).await;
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
    let task = tokio::spawn(async move {
        while let Ok(msg) = read_frame::<_, ServerMsg>(&mut r).await {
            if let ServerMsg::InspectReplica { req, pane } = msg {
                let reply = ClientMsg::ReplicaState {
                    req,
                    pane,
                    lines: lines.clone(),
                };
                if write_frame(&mut w, &reply).await.is_err() {
                    break;
                }
            }
        }
    });
    let (_, typer) = hello(sock).await;
    (pane, typer, task)
}

async fn inspect(sock: &std::path::Path, session: &str) -> PaneStateReport {
    let (mut r, mut w) = hello(sock).await;
    write_frame(
        &mut w,
        &ClientMsg::InspectPane {
            pane: None,
            session: Some(session.into()),
        },
    )
    .await
    .unwrap();
    match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::PaneState(rep) => rep,
        other => panic!("expected PaneState, got {other:?}"),
    }
}

fn line<'a>(lines: &'a [(String, String)], key: &str) -> &'a str {
    lines
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .unwrap_or_else(|| panic!("no {key:?} in {lines:?}"))
}

/// The cursor row's text, from `Term::inspect`'s `col:'c'/w` cells.
fn cursor_row_text(lines: &[(String, String)]) -> String {
    let cells = lines
        .iter()
        .find(|(k, _)| k.ends_with("(cursor) cells"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    cells
        .split(' ')
        .filter_map(|tok| {
            let (_, rest) = tok.split_once(':')?;
            let rest = rest.strip_prefix('\'')?;
            rest.split_once("'/").map(|(c, _)| c.to_string())
        })
        .collect()
}

#[tokio::test]
async fn inspect_reports_plyd_and_each_window() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}in", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (child, sock) = spawn_daemon(&tmp).await;
    let _scratch = Scratch(child, tmp.clone());
    let res = timeout(Duration::from_secs(20), async {
        let fake = vec![("size".to_string(), "from the window".to_string())];
        let (pane, _w, _task) = fake_window(&sock, "ins", fake.clone()).await;
        let rep = inspect(&sock, "ins").await;
        assert_eq!(rep.pane, pane, "the session's focused pane");
        assert_eq!(rep.session, "ins");
        assert_eq!(rep.windows, 1);
        assert_eq!(line(&rep.daemon, "size"), "24 rows x 80 cols");
        assert_eq!(line(&rep.daemon, "pending wrap"), "off");
        assert_eq!(rep.replicas.len(), 1, "the window answered");
        assert_eq!(rep.replicas[0].lines, fake);
        // A pane that isn't there, and a session that isn't: refused.
        let (mut r, mut w) = hello(&sock).await;
        write_frame(
            &mut w,
            &ClientMsg::InspectPane {
                pane: Some(PaneId(999_999)),
                session: None,
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Error(e) => assert!(e.contains("no such pane"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }
    })
    .await;
    res.expect("timed out");
}

#[tokio::test]
async fn plyd_releases_a_stalled_synchronized_update() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}sy", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (child, sock) = spawn_daemon(&tmp).await;
    let _scratch = Scratch(child, tmp.clone());
    let res = timeout(Duration::from_secs(30), async {
        let (pane, mut w, _task) = fake_window(&sock, "syn", Vec::new()).await;
        // Begin a synchronized update, draw into it, then stall: no ESU,
        // and nothing more on the pane for 30 s.
        write_frame(
            &mut w,
            &ClientMsg::SendInputTo {
                session: "syn".into(),
                pane: Some(pane),
                bytes: b"printf '\\033[?2026hPLY%s' HELD; sleep 30\r".to_vec(),
            },
        )
        .await
        .unwrap();
        // Held first (the daemon parses nothing past the BSU)…
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut held = false;
        loop {
            let rep = inspect(&sock, "syn").await;
            let sync = line(&rep.daemon, "synchronized update (2026)").to_string();
            if sync.starts_with("holding") {
                held = true;
            }
            // …then released by plyd's own tick, with the frame drawn.
            if held && sync == "off" {
                assert!(
                    cursor_row_text(&rep.daemon).contains("PLYHELD"),
                    "{:?}",
                    rep.daemon
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "still {sync} (held seen: {held})"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    res.expect("timed out");
}
