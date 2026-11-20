// Two clients on one session: the session runs at the smaller window
// size, and grows back when the small client goes away.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn bin_path() -> std::path::PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

async fn spawn_daemon(tmp: &std::path::Path) -> (Child, std::path::PathBuf) {
    std::fs::create_dir_all(tmp).unwrap();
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
    (child, sock)
}

async fn attach(
    sock: &std::path::Path,
    name: &str,
    cols: u16,
    rows: u16,
) -> (OwnedReadHalf, OwnedWriteHalf, LayoutSnapshot) {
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
            cols,
            rows,
        },
    )
    .await
    .unwrap();
    let layout = match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
        ServerMsg::Attached { layout, .. } => layout,
        other => panic!("expected Attached, got {other:?}"),
    };
    (r, w, layout)
}

async fn wait_layout(
    r: &mut OwnedReadHalf,
    pred: impl Fn(&LayoutSnapshot) -> bool,
) -> LayoutSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Ok(Ok(ServerMsg::Layout(l))) =
            timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
            && pred(&l)
        {
            return l;
        }
    }
    panic!("no matching Layout within 5 s");
}

#[tokio::test]
async fn session_runs_at_the_smallest_client_size() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}m", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r1, _w1, l1) = attach(&sock, "m", 120, 40).await;
        assert_eq!((l1.cols, l1.rows), (120, 40));
        let (r2, w2, l2) = attach(&sock, "m", 80, 24).await;
        assert_eq!((l2.cols, l2.rows), (80, 24));
        wait_layout(&mut r1, |l| l.cols == 80 && l.rows == 24).await;
        // The small client leaves: the session grows back for the big one.
        drop(w2);
        drop(r2);
        wait_layout(&mut r1, |l| l.cols == 120 && l.rows == 40).await;
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}

#[tokio::test]
async fn clients_keep_their_own_window_and_focus() {
    let tmp = std::path::PathBuf::from(format!("/tmp/p{:x}f", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut child, sock) = spawn_daemon(&tmp).await;
    let res = timeout(Duration::from_secs(20), async {
        let (mut r1, mut w1, l1) = attach(&sock, "m", 80, 24).await;
        let a = l1.focused;
        let (mut r2, mut w2, _l2) = attach(&sock, "m", 80, 24).await;

        // Client 2 opens a window: it moves there, client 1 stays put.
        write_frame(&mut w2, &ClientMsg::NewWindow).await.unwrap();
        let l2 = wait_layout(&mut r2, |l| l.windows.len() == 2).await;
        assert_eq!(l2.active, 1);
        let l1 = wait_layout(&mut r1, |l| l.windows.len() == 2).await;
        assert_eq!(l1.active, 0);
        assert_eq!(l1.focused, a);
        let b = l2.focused;
        assert_ne!(a, b);

        // Client 1 splits its pane; client 2 keeps looking at window 2.
        write_frame(
            &mut w1,
            &ClientMsg::SplitPane {
                from: a,
                dir: ply_protocol::SplitDir::Vertical,
                cmd: None,
                env: vec![],
            },
        )
        .await
        .unwrap();
        let l1 = wait_layout(&mut r1, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.windows[0].tree)).len() == 2
        })
        .await;
        assert_eq!(l1.active, 0);
        let c = l1.focused;
        assert_ne!(c, a);
        let l2 = wait_layout(&mut r2, |l| {
            ply_mux::leaves(&ply_mux::from_wire(&l.windows[0].tree)).len() == 2
        })
        .await;
        assert_eq!(l2.active, 1);
        assert_eq!(l2.focused, b);

        // Both on window 1 now: each keeps its own focused pane there.
        write_frame(&mut w2, &ClientMsg::FocusPane { pane: a })
            .await
            .unwrap();
        let l2 = wait_layout(&mut r2, |l| l.active == 0).await;
        assert_eq!(l2.focused, a);
        assert_eq!(l2.windows[0].focused, a);
        let l1 = wait_layout(&mut r1, |l| l.windows.len() == 2).await;
        assert_eq!(l1.focused, c);
        assert_eq!(l1.windows[0].focused, c);

        // A newcomer lands on the session default: the last activity.
        let (_r3, _w3, l3) = attach(&sock, "m", 80, 24).await;
        assert_eq!(l3.focused, a);
    })
    .await;
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
    res.expect("timed out");
}
