// Daemon connection task that runs on a dedicated tokio thread and bridges to
// the winit event loop via EventLoopProxy<UserEvent>.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::mpsc::UnboundedReceiver;
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;

/// plyd's socket: `$XDG_RUNTIME_DIR/ply/sock`, else `run/sock` in ply's
/// folder (`~/.klugutils/data/ply`).
pub fn daemon_socket_path() -> PathBuf {
    ply_config::paths::socket_path()
}

/// Connect and complete the `Hello` exchange. A daemon from a different
/// release replies `VersionMismatch` and then either hot-swaps onto the
/// plyd installed beside this binary (same pid, every shell kept) or, if
/// nothing new is installed, exits so `ensure_connection` can spawn ours.
/// Either way the next `Hello` gets through, so keep trying for a while
/// rather than waiting for the old pid to go — after a swap it never does.
/// A daemon too old to know `VersionMismatch` refuses with `Error`; that
/// one is stopped and replaced, once.
pub async fn connect_and_handshake() -> Result<UnixStream> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut mismatches = 0;
    let mut replaced_stale = false;
    let mut last_err = anyhow::anyhow!("could not complete handshake with plyd");
    loop {
        match hello(ensure_connection().await?).await {
            Ok((stream, ServerMsg::Hello(_))) => return Ok(stream),
            Ok((_, ServerMsg::VersionMismatch { daemon, client })) => {
                tracing::info!(%daemon, %client, "plyd is a different build; waiting for it to switch");
                mismatches += 1;
                last_err = anyhow::anyhow!("plyd {daemon} keeps refusing ply {client}");
                if mismatches > 3 {
                    return Err(last_err);
                }
            }
            Ok((_, ServerMsg::Error(e))) if !replaced_stale => {
                // Pre-1.1 daemons can't say VersionMismatch; they refuse
                // the newer protocol number instead. They also don't exit
                // on their own, so ask the OS to stop them.
                tracing::warn!(%e, "stale plyd refused handshake; replacing it");
                replaced_stale = true;
                stop_stale_daemon();
                wait_for_daemon_exit().await;
                continue;
            }
            Ok((_, ServerMsg::Error(e))) => anyhow::bail!("daemon refused handshake: {e}"),
            Ok(_) => anyhow::bail!("unexpected first frame from daemon"),
            // The daemon hung up mid-handshake: it is exiting or exec'ing.
            Err(e) => last_err = e,
        }
        if tokio::time::Instant::now() > deadline {
            return Err(last_err);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Send our `Hello` on `stream` and read the daemon's reply.
pub(crate) async fn hello(stream: UnixStream) -> Result<(UnixStream, ServerMsg)> {
    let (mut reader, mut writer) = stream.into_split();
    write_frame(
        &mut writer,
        &ClientMsg::Hello(Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .await?;
    let reply: ServerMsg = read_frame(&mut reader).await?;
    Ok((reader.reunite(writer)?, reply))
}

/// Wait (bounded) for the old daemon's socket to stop accepting, so the
/// next `ensure_connection` spawns a fresh one instead of reconnecting.
async fn wait_for_daemon_exit() {
    let path = daemon_socket_path();
    for _ in 0..50 {
        if UnixStream::connect(&path).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    tracing::warn!("old plyd still listening after 2s; spawning anyway");
}

/// Last resort for daemons older than the version handshake: terminate
/// any `plyd` owned by this user.
fn stop_stale_daemon() {
    let _ = std::process::Command::new("pkill")
        .args(["-x", "plyd"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The plyd a window starts when there is none: next to the current
/// executable, else `plyd` on PATH. `restart now` checks this one.
pub fn plyd_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("plyd")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("plyd"))
}

/// Try to connect; on first failure, spawn plyd next to current_exe and retry.
pub async fn ensure_connection() -> Result<UnixStream> {
    let path = daemon_socket_path();

    if let Ok(stream) = UnixStream::connect(&path).await {
        return Ok(stream);
    }

    // Spawn plyd. Look first next to the current executable, then on PATH.
    let cmd_path = plyd_path();

    tracing::info!(?cmd_path, "spawning daemon");
    // macOS: responsible for itself, so what runs in its panes asks macOS
    // as Plyterm, not as this window or the terminal that ran it.
    let spawned = crate::spawn_plyd::spawn(&cmd_path, &[])
        .with_context(|| format!("spawn plyd via {cmd_path:?}"))?;
    tracing::info!(pid = spawned.pid, own = spawned.own, "plyd started");
    crate::spawn_plyd::note(&path, spawned);

    // Poll the socket until it appears.
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Ok(stream) = UnixStream::connect(&path).await {
            return Ok(stream);
        }
    }
    anyhow::bail!("daemon did not become reachable at {path:?}")
}

/// What to re-attach to after the daemon drops us: the session last
/// attached (or confirmed by the daemon) and the size last sent.
#[derive(Clone, Debug, Default)]
struct Reattach {
    session: Option<String>,
    cols: u16,
    rows: u16,
}

impl Reattach {
    /// Follow the app's own requests…
    fn note_sent(&mut self, msg: &ClientMsg) {
        match msg {
            ClientMsg::Attach {
                session,
                cols,
                rows,
            } => {
                self.session = Some(session.clone());
                (self.cols, self.rows) = (*cols, *rows);
            }
            ClientMsg::ResizeWindow { cols, rows } => (self.cols, self.rows) = (*cols, *rows),
            _ => {}
        }
    }

    /// …and the daemon's word on where we actually are.
    fn note_received(&mut self, msg: &ServerMsg) {
        match msg {
            ServerMsg::Attached { session, .. } => self.session = Some(session.clone()),
            ServerMsg::SessionsCleared { kept } => self.session = Some(kept.clone()),
            ServerMsg::SessionRenamed { old, new } if self.session.as_ref() == Some(old) => {
                self.session = Some(new.clone())
            }
            _ => {}
        }
    }

    fn first_msg(&self) -> ClientMsg {
        match &self.session {
            Some(s) => ClientMsg::Attach {
                session: s.clone(),
                cols: self.cols,
                rows: self.rows,
            },
            None => ClientMsg::ListSessions,
        }
    }
}

/// Backoff between reconnect attempts: 100 ms doubling to 1 s, 10 s in
/// all. A daemon hot-swapping itself is back within a few hundred ms.
fn reconnect_delays() -> impl Iterator<Item = Duration> {
    let mut total = Duration::ZERO;
    std::iter::successors(Some(Duration::from_millis(100)), |d| {
        Some((*d * 2).min(Duration::from_secs(1)))
    })
    .take_while(move |d| {
        total += *d;
        total <= Duration::from_secs(10)
    })
}

enum Attempt {
    /// Attached; with it, the release the daemon said it is.
    Attached(UnixStream, String),
    /// Not there yet (refused, hung up, slow): try again after a pause.
    Retry(anyhow::Error),
    /// The daemon answered and won't have us; it won't change its mind.
    GiveUp(Lost),
}

/// Why the daemon couldn't be found again, and its release when it said:
/// a window can still follow a daemon that won't serve it.
#[derive(Debug)]
pub(crate) struct Lost {
    pub why: anyhow::Error,
    pub daemon: Option<String>,
}

impl Lost {
    fn plain(why: anyhow::Error) -> Self {
        Self { why, daemon: None }
    }
}

/// Find the daemon again after it dropped us, and re-attach. Connect
/// only, never spawn: a daemon mid-swap still owns the socket and its
/// listening fd, so the connect lands in its backlog and is answered by
/// the new image — and a second daemon on the same state file is the one
/// outcome worse than a lost connection.
/// On success, the daemon's release comes back with the stream.
async fn reconnect(
    path: &std::path::Path,
    target: &Reattach,
) -> std::result::Result<(UnixStream, String), Lost> {
    let mut last = anyhow::anyhow!("no attempt made");
    for delay in reconnect_delays() {
        tokio::time::sleep(delay).await;
        let attempt =
            match tokio::time::timeout(Duration::from_secs(5), try_reattach(path, target)).await {
                Ok(a) => a,
                Err(_) => Attempt::Retry(anyhow::anyhow!("plyd did not answer")),
            };
        match attempt {
            Attempt::Attached(stream, daemon) => return Ok((stream, daemon)),
            Attempt::GiveUp(lost) => return Err(lost),
            Attempt::Retry(e) => last = e,
        }
    }
    Err(Lost::plain(last))
}

async fn try_reattach(path: &std::path::Path, target: &Reattach) -> Attempt {
    let stream = match UnixStream::connect(path).await {
        Ok(s) => s,
        Err(e) => return Attempt::Retry(e.into()),
    };
    match hello(stream).await {
        Ok((mut stream, ServerMsg::Hello(h))) => {
            match write_frame(&mut stream, &target.first_msg()).await {
                Ok(()) => Attempt::Attached(stream, h.version),
                Err(e) => Attempt::Retry(e.into()),
            }
        }
        // Don't knock again: a daemon that says this is already stepping
        // aside, and asking twice changes nothing. The window follows it
        // onto the installed build (`follow`), or the installer relaunches
        // it.
        Ok((_, ServerMsg::VersionMismatch { daemon, .. })) => Attempt::GiveUp(Lost {
            why: anyhow::anyhow!("plyd is now {daemon}"),
            daemon: Some(daemon),
        }),
        Ok((_, ServerMsg::Error(e))) => Attempt::GiveUp(Lost {
            daemon: crate::follow::daemon_in_refusal(&e).map(String::from),
            why: anyhow::anyhow!("plyd refused: {e}"),
        }),
        Ok(_) => Attempt::GiveUp(Lost::plain(anyhow::anyhow!(
            "unexpected first frame from plyd"
        ))),
        Err(e) => Attempt::Retry(e),
    }
}

/// What a window attaches to when it starts.
pub enum Launch {
    /// A session asked for (`ply attach`, `$PLY_SESSION`, a window
    /// following its daemon): attached even with another window on it.
    Named(String),
    /// A bare `ply`: this session (the last one, else `default`) unless a
    /// window is on it already ([`crate::open_windows::choose`]).
    Bare(String),
}

pub async fn run(
    proxy: EventLoopProxy<UserEvent>,
    mut commands: UnboundedReceiver<ClientMsg>,
    initial_cols: u16,
    initial_rows: u16,
    launch: Launch,
    auto_attach: bool,
) -> Result<()> {
    let mut stream = connect_and_handshake().await?;
    // Attach (or create) the named session immediately — or, without
    // auto-attach, ask for the session list so the picker can populate;
    // the app sends `ClientMsg::Attach` itself once the user confirms.
    // A bare launch chooses and attaches in one step, under the lock
    // other windows starting now wait on.
    let (session, attached) = match launch {
        Launch::Bare(base) if auto_attach => {
            let p = proxy.clone();
            let name = crate::open_windows::attach_bare(
                &mut stream,
                &crate::open_windows::Places::real(),
                &base,
                initial_cols,
                initial_rows,
                |msg| {
                    let _ = p.send_event(UserEvent::Server(msg));
                },
            )
            .await?;
            (Some(name), true)
        }
        Launch::Named(session) | Launch::Bare(session) => (Some(session), false),
    };
    let mut target = Reattach {
        session: session.filter(|_| auto_attach),
        cols: initial_cols,
        rows: initial_rows,
    };
    if !attached {
        write_frame(&mut stream, &target.first_msg()).await?;
    }
    let target = std::sync::Arc::new(std::sync::Mutex::new(std::mem::take(&mut target)));

    loop {
        let (mut reader, mut writer) = stream.into_split();
        // Reader task: server -> proxy. Ends by reporting why.
        let (lost_tx, mut lost_rx) = tokio::sync::oneshot::channel::<String>();
        let proxy_for_reader = proxy.clone();
        let target_r = target.clone();
        let read_task = tokio::spawn(async move {
            let why = loop {
                match read_frame::<_, ServerMsg>(&mut reader).await {
                    Ok(msg) => {
                        if let Ok(mut t) = target_r.lock() {
                            t.note_received(&msg);
                        }
                        if proxy_for_reader.send_event(UserEvent::Server(msg)).is_err() {
                            break "window closed".to_string();
                        }
                    }
                    Err(e) => break e.to_string(),
                }
            };
            let _ = lost_tx.send(why);
        });

        // Writer loop: commands -> server, until the app is done or the
        // daemon goes away.
        let lost = loop {
            tokio::select! {
                msg = commands.recv() => {
                    let Some(msg) = msg else {
                        let _ = writer.shutdown().await;
                        read_task.abort();
                        return Ok(());
                    };
                    if let Ok(mut t) = target.lock() {
                        t.note_sent(&msg);
                    }
                    if let Err(e) = write_frame(&mut writer, &msg).await {
                        break e.to_string();
                    }
                }
                why = &mut lost_rx => break why.unwrap_or_else(|_| "reader stopped".into()),
            }
        };
        read_task.abort();
        if proxy.send_event(UserEvent::Reconnecting).is_err() {
            return Ok(());
        }
        // The daemon hung up: after a hot-swap that is the old image
        // going, and the same pid is about to answer from the new one.
        // Keystrokes typed meanwhile wait in `commands` and go out after
        // the re-attach, to the same pane ids.
        tracing::info!(%lost, "lost plyd; reconnecting");
        let snapshot = target.lock().map(|t| t.clone()).unwrap_or_default();
        match reconnect(&daemon_socket_path(), &snapshot).await {
            Ok((s, daemon)) => {
                tracing::info!(session = ?snapshot.session, %daemon, "reconnected to plyd");
                stream = s;
                // A swap onto another build: the window follows it.
                if proxy
                    .send_event(UserEvent::DaemonBuild {
                        version: daemon,
                        lost: None,
                    })
                    .is_err()
                {
                    return Ok(());
                }
            }
            Err(Lost {
                why,
                daemon: Some(daemon),
            }) => {
                let _ = proxy.send_event(UserEvent::DaemonBuild {
                    version: daemon,
                    lost: Some(format!("{lost}; {why}")),
                });
                return Ok(());
            }
            Err(Lost { why, daemon: None }) => {
                let _ = proxy.send_event(UserEvent::Disconnected(format!("{lost}; {why}")));
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The GUI's own reconnect, against a real plyd hot-swapping itself:
    /// it re-attaches to the same session and pane, and the shell on the
    /// other end is the one that was there before. Needs `plyd` built
    /// in the target directory above the test, as `cargo test --workspace` does.
    #[tokio::test]
    async fn reconnects_across_a_daemon_hot_swap() {
        // Another package's binary, so no CARGO_BIN_EXE: the nearest
        // directory above this test that holds one (target/debug, however
        // deep cargo files the test itself — it moved in cargo 1.100).
        let exe = std::env::current_exe().unwrap();
        let plyd = exe
            .ancestors()
            .map(|d| d.join("plyd"))
            .find(|p| p.is_file())
            .expect("build plyd first: cargo build -p ply-daemon");
        let dir = PathBuf::from(format!("/tmp/p{:x}hgu", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        struct Guard(std::process::Child, PathBuf);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
                let _ = std::fs::remove_dir_all(&self.1);
            }
        }
        let child = std::process::Command::new(&plyd)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("PLY_STATE_DIR", &dir)
            .env("PLY_NO_RC", "1")
            .env("SHELL", "/bin/sh")
            .env_remove("HOME")
            .env_remove("PLYD_EXEC_PATH")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let guard = Guard(child, dir.clone());
        let sock = dir.join("ply/sock");

        let run = async {
            let target = Reattach {
                session: Some("gui".into()),
                cols: 80,
                rows: 24,
            };
            // First contact goes through the same path.
            let (stream, daemon) = reconnect(&sock, &target).await.unwrap();
            assert_eq!(daemon, env!("CARGO_PKG_VERSION"));
            let (mut r, mut w) = stream.into_split();
            let mut out: Vec<u8> = Vec::new();
            let pane = loop {
                if let ServerMsg::Attached { layout, .. } = read_frame(&mut r).await.unwrap() {
                    break layout.focused;
                }
            };
            let pid_of = |out: &[u8]| {
                let s = String::from_utf8_lossy(out);
                let i = s.rfind("PLYPID")?;
                s[i + 6..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<i32>()
                    .ok()
            };
            let ask = ClientMsg::SendInput {
                pane,
                bytes: b"printf 'PLYPID%s\n' $$\n".to_vec(),
            };
            write_frame(&mut w, &ask).await.unwrap();
            let shell = loop {
                if let ServerMsg::PaneOutput { bytes, .. } = read_frame(&mut r).await.unwrap() {
                    out.extend_from_slice(&bytes);
                    if let Some(p) = pid_of(&out) {
                        break p;
                    }
                }
            };

            // Exactly this daemon, by pid.
            let sent = std::process::Command::new("/bin/kill")
                .args(["-USR1", &guard.0.id().to_string()])
                .status()
                .unwrap();
            assert!(sent.success());
            while read_frame::<_, ServerMsg>(&mut r).await.is_ok() {}

            let (stream, _) = reconnect(&sock, &target).await.expect("reconnects");
            let (mut r, mut w) = stream.into_split();
            let again = loop {
                if let ServerMsg::Attached { layout, .. } = read_frame(&mut r).await.unwrap() {
                    break layout.focused;
                }
            };
            assert_eq!(again, pane, "same pane after the swap");
            write_frame(&mut w, &ask).await.unwrap();
            let mut out = Vec::new();
            let after = loop {
                if let ServerMsg::PaneOutput { bytes, .. } = read_frame(&mut r).await.unwrap() {
                    out.extend_from_slice(&bytes);
                    if let Some(p) = pid_of(&out) {
                        break p;
                    }
                }
            };
            assert_eq!(after, shell, "same shell after the swap");
        };
        tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("timed out");
        drop(guard);
    }

    #[test]
    fn reconnect_backs_off_to_a_second_within_ten() {
        let d: Vec<u64> = reconnect_delays().map(|d| d.as_millis() as u64).collect();
        assert_eq!(&d[..5], &[100, 200, 400, 800, 1000]);
        assert!(d.iter().all(|&ms| ms <= 1000));
        assert!(d.iter().sum::<u64>() <= 10_000);
        assert!(d.iter().sum::<u64>() > 9_000, "gives up too early: {d:?}");
    }

    /// After a hot-swap the window re-attaches to where it was: the
    /// session it last attached (or was renamed / moved to) at the size it
    /// last sent — not the session it was launched with.
    #[test]
    fn reattach_follows_the_session_and_size() {
        let mut t = Reattach {
            session: None,
            cols: 80,
            rows: 24,
        };
        assert!(matches!(t.first_msg(), ClientMsg::ListSessions));
        t.note_sent(&ClientMsg::Attach {
            session: "work".into(),
            cols: 100,
            rows: 30,
        });
        t.note_sent(&ClientMsg::ResizeWindow {
            cols: 120,
            rows: 40,
        });
        t.note_received(&ServerMsg::SessionRenamed {
            old: "work".into(),
            new: "job".into(),
        });
        t.note_received(&ServerMsg::SessionRenamed {
            old: "other".into(),
            new: "nope".into(),
        });
        match t.first_msg() {
            ClientMsg::Attach {
                session,
                cols,
                rows,
            } => assert_eq!((session.as_str(), cols, rows), ("job", 120, 40)),
            other => panic!("expected Attach, got {other:?}"),
        }
        t.note_received(&ServerMsg::SessionsCleared {
            kept: "fresh".into(),
        });
        assert!(matches!(t.first_msg(), ClientMsg::Attach { session, .. } if session == "fresh"));
    }
}
