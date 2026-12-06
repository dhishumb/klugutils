// Finished-task notices, end to end: a scratch plyd (its own HOME, socket
// and state), real zsh shells with ply's integration in real ptys, and a
// test client standing in for a window. Nothing here touches a desktop:
// a `Notice` is only a message to the window, which would show it.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ply_protocol::{
    ClientMsg, Hello, Mark, NoticeKind, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame,
    write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

fn zsh() -> Option<&'static str> {
    ["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

/// The tag dir and its daemon; dropping it kills the daemon and removes
/// the dir, whatever the test did.
struct Scratch {
    dir: std::path::PathBuf,
    daemon: Child,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn scratch(tag: &str) -> Scratch {
    let dir = std::path::PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = dir.join(".klugutils/data/ply");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(
        cfg.join("config.toml"),
        format!(
            "[shell]\nprogram = \"{}\"\nlogin = false\nhistory = false\n\n[notify]\nmin_seconds = 1\n",
            zsh().unwrap()
        ),
    )
    .unwrap();
    let daemon = Command::new(env!("CARGO_BIN_EXE_plyd"))
        .env("XDG_RUNTIME_DIR", &dir)
        .env("PLY_STATE_DIR", &dir)
        .env("HOME", &dir)
        .env_remove("KLUG_HOME")
        .env_remove("ZDOTDIR")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("PLY_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn plyd");
    let s = Scratch { dir, daemon };
    let sock = s.dir.join("ply/sock");
    for _ in 0..200 {
        if sock.exists() && UnixStream::connect(&sock).await.is_ok() {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("socket never came up at {sock:?}");
}

async fn hello(
    sock: &std::path::Path,
    protocol: u32,
) -> (OwnedReadHalf, OwnedWriteHalf, ServerMsg) {
    let (mut r, mut w) = UnixStream::connect(sock).await.unwrap().into_split();
    write_frame(
        &mut w,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: protocol,
        }),
    )
    .await
    .unwrap();
    let reply = read_frame::<_, ServerMsg>(&mut r).await.unwrap();
    (r, w, reply)
}

async fn attach(sock: &std::path::Path, session: &str) -> (OwnedReadHalf, OwnedWriteHalf, PaneId) {
    let (mut r, mut w, _) = hello(sock, PROTOCOL_VERSION).await;
    write_frame(
        &mut w,
        &ClientMsg::Attach {
            session: session.into(),
            cols: 100,
            rows: 30,
        },
    )
    .await
    .unwrap();
    loop {
        if let ServerMsg::Attached { layout, .. } =
            read_frame::<_, ServerMsg>(&mut r).await.unwrap()
        {
            return (r, w, layout.focused);
        }
    }
}

/// Read until `want` picks a message out, keeping the last `Marks`.
async fn until<T>(
    r: &mut OwnedReadHalf,
    marks: &mut Vec<(PaneId, Mark)>,
    what: &str,
    want: impl Fn(&ServerMsg, &[(PaneId, Mark)]) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    // What has arrived already may answer it.
    if let Some(t) = want(&ServerMsg::Ack, marks) {
        return t;
    }
    while Instant::now() < deadline {
        let Ok(Ok(msg)) = timeout(Duration::from_millis(300), read_frame::<_, ServerMsg>(r)).await
        else {
            continue;
        };
        if let ServerMsg::Marks(m) = &msg {
            *marks = m.iter().map(|m| (m.pane, m.mark)).collect();
        }
        if let Some(t) = want(&msg, marks) {
            return t;
        }
    }
    panic!("never saw {what}; marks {marks:?}");
}

async fn type_into(w: &mut OwnedWriteHalf, session: &str, pane: PaneId, line: &str) {
    write_frame(
        w,
        &ClientMsg::SendInputTo {
            session: session.into(),
            pane: Some(pane),
            bytes: format!("{line}\r").into_bytes(),
        },
    )
    .await
    .unwrap();
}

/// The four situations of the plan, through one daemon:
/// - a command finishing in another session (not attached to by any
///   window) marks its pane ✗ and, having run past `min_seconds`, gets a
///   desktop notice with its command line, time and place;
/// - a program's own notification there (`OSC 777`, Claude Code's
///   channel under `TERM_PROGRAM=ghostty`) marks • and gets one too;
/// - the pane the focused window shows gets nothing for its `OSC 9`;
/// - with the window unfocused, the same pane's bell marks it, and the
///   focus coming back clears it.
#[tokio::test]
async fn notices_reach_a_window_from_a_session_it_is_not_on() {
    if zsh().is_none() {
        return;
    }
    let s = scratch("nt").await;
    let sock = s.dir.join("ply/sock");
    let res = timeout(Duration::from_secs(60), async {
        // "away" exists, with nobody on it: its window came and went.
        let (_, _, away) = attach(&sock, "away").await;
        // The window: on "here", focused.
        let (mut r, mut w, here) = attach(&sock, "here").await;
        write_frame(&mut w, &ClientMsg::WindowFocus { focused: true })
            .await
            .unwrap();
        let mut marks = Vec::new();

        // Wait for both prompts, so the integration's hooks are in.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        type_into(&mut w, "away", away, "sleep 1.5; false").await;
        let n = until(&mut r, &mut marks, "the away command's notice", |m, _| match m {
            ServerMsg::Notice(n) => Some(n.clone()),
            _ => None,
        })
        .await;
        assert_eq!((n.session.as_str(), n.pane, n.tab, n.pane_index), ("away", away, 0, 1));
        let NoticeKind::Done { exit, secs, cmd } = &n.kind else {
            panic!("{n:?}")
        };
        assert_eq!(*exit, Some(1));
        assert!(*secs >= 1, "{secs}");
        assert_eq!(cmd, "sleep 1.5; false");
        until(&mut r, &mut marks, "away's ✗", |_, m| {
            m.contains(&(away, Mark::Failed)).then_some(())
        })
        .await;

        // The pane in front of the focused window: OSC 9 says nothing.
        // Then a notification from away, which does; by the time it
        // arrives the first has long been decided.
        type_into(&mut w, "here", here, r"printf '\033]9;%s\007' 'from here'").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        type_into(
            &mut w,
            "away",
            away,
            r"printf '\033]777;notify;%s;%s\033\\' 'Claude Code' 'Claude is waiting for your input'; sleep 20",
        )
        .await;
        let n = until(&mut r, &mut marks, "away's notification", |m, _| match m {
            ServerMsg::Notice(n) => Some(n.clone()),
            _ => None,
        })
        .await;
        assert_eq!(n.pane, away);
        assert_eq!(
            n.kind,
            NoticeKind::Attention {
                title: "Claude Code".into(),
                body: "Claude is waiting for your input".into()
            }
        );
        until(&mut r, &mut marks, "away's •", |_, m| {
            m.contains(&(away, Mark::Attention)).then_some(())
        })
        .await;
        assert!(!marks.iter().any(|(p, _)| *p == here), "{marks:?}");

        // Ply in the background: now the pane it shows counts as unseen.
        write_frame(&mut w, &ClientMsg::WindowFocus { focused: false })
            .await
            .unwrap();
        type_into(&mut w, "here", here, r"printf '\007'; sleep 20").await;
        until(&mut r, &mut marks, "here's bell, unfocused", |_, m| {
            m.contains(&(here, Mark::Attention)).then_some(())
        })
        .await;
        write_frame(&mut w, &ClientMsg::WindowFocus { focused: true })
            .await
            .unwrap();
        until(&mut r, &mut marks, "here's mark cleared on focus", |_, m| {
            (!m.iter().any(|(p, _)| *p == here)).then_some(())
        })
        .await;
        assert!(marks.contains(&(away, Mark::Attention)), "away's stays: {marks:?}");

        // Switching to "away" is viewing it.
        write_frame(
            &mut w,
            &ClientMsg::Attach {
                session: "away".into(),
                cols: 100,
                rows: 30,
            },
        )
        .await
        .unwrap();
        until(&mut r, &mut marks, "away's mark cleared on view", |_, m| {
            m.is_empty().then_some(())
        })
        .await;
    })
    .await;
    drop(s);
    res.expect("timed out");
}

/// A window from before the notices (protocol 27) is refused at the
/// handshake, as every protocol change has been — it follows the daemon
/// to the new build (`ply-gui`'s `follow`) — and is never sent a message
/// it can't decode. A one-shot CLI connection on the current protocol
/// that never attaches isn't sent marks either.
#[tokio::test]
async fn an_older_window_is_refused_and_cli_connections_hear_nothing() {
    if zsh().is_none() {
        return;
    }
    let s = scratch("no").await;
    let sock = s.dir.join("ply/sock");
    let res = timeout(Duration::from_secs(30), async {
        let (_, _, reply) = hello(&sock, PROTOCOL_VERSION - 1).await;
        match reply {
            ServerMsg::Error(e) => assert!(e.contains("incompatible protocol"), "{e}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        let (mut r, mut w, _) = hello(&sock, PROTOCOL_VERSION).await;
        write_frame(&mut w, &ClientMsg::ListSessions).await.unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Sessions(_) => {}
            other => panic!("expected Sessions, got {other:?}"),
        }
        // Something to mark, made by a window that then goes.
        let (_, _, pane) = attach(&sock, "bg").await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        write_frame(
            &mut w,
            &ClientMsg::SendInputTo {
                session: "bg".into(),
                pane: Some(pane),
                bytes: b"printf '\\007'; sleep 20\r".to_vec(),
            },
        )
        .await
        .unwrap();
        match read_frame::<_, ServerMsg>(&mut r).await.unwrap() {
            ServerMsg::Ack => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        // Nothing more for the CLI connection.
        let more = timeout(Duration::from_secs(2), read_frame::<_, ServerMsg>(&mut r)).await;
        assert!(more.is_err(), "a CLI connection was sent {more:?}");
        // The mark is there for the next window.
        let (mut r2, _w2, _) = attach(&sock, "other").await;
        let mut marks = Vec::new();
        until(&mut r2, &mut marks, "bg's mark for a new window", |_, m| {
            m.contains(&(pane, Mark::Attention)).then_some(())
        })
        .await;
    })
    .await;
    drop(s);
    res.expect("timed out");
}
