//! `ply __bridge`: a remote window's way in. The window runs `ssh <host>
//! ply __bridge` and speaks the ordinary protocol over ssh's stdin and
//! stdout; this end, that host's own installed `ply`, hands the bytes to
//! and from its plyd's socket.
//!
//! It is a byte pipe with a gate in front. A `Hello` from another release
//! makes plyd step aside (hot-swap, or persist and exit: `connection.rs`
//! `hello_verdict` / `step_aside`). From a local window that is how an
//! upgrade lands; from another computer it would restart someone's daemon
//! and, with nothing newer installed, end every shell on it. So the
//! client's `Hello` is checked here first, against this `ply` and against
//! the release the running plyd publishes beside its socket
//! (`<run>/version`), and plyd only ever sees a `Hello` from its own
//! release. Every refusal is one `ServerMsg::Error` frame, then exit 1.
//! The bridge never starts a daemon either: none running is a refusal too.

use std::path::PathBuf;
use std::time::SystemTime;

use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, write_frame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

/// The largest first frame read: a `Hello` is a few dozen bytes, and
/// nothing bigger is read from a peer that hasn't been let in.
const HELLO_MAX: usize = 4096;

/// What the bridge checks a client against.
#[derive(Debug, Clone)]
pub struct Gate {
    /// This machine's name, for the messages.
    pub host: String,
    /// This `ply`'s release and protocol.
    pub version: String,
    pub protocol: u32,
    /// plyd's socket and the version file beside it.
    pub socket: PathBuf,
    pub version_file: PathBuf,
}

impl Gate {
    /// This machine, this build, plyd's own paths.
    pub fn here() -> Self {
        Self {
            host: hostname(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol: PROTOCOL_VERSION,
            socket: ply_config::paths::socket_path(),
            version_file: ply_config::paths::version_path(),
        }
    }

    fn no_plyd(&self) -> String {
        format!(
            "no plyd running on {} (open ply there once to start it)",
            self.host
        )
    }

    /// The socket to plyd, or why this client may not have it. Nothing
    /// is sent to plyd here.
    pub async fn admit(&self, hello: &Hello) -> Result<UnixStream, String> {
        let host = &self.host;
        let ours = &self.version;
        if hello.version != *ours {
            return Err(format!(
                "{host} runs ply {ours}, this window is ply {}: install the same release on both",
                hello.version
            ));
        }
        if hello.protocol_version != self.protocol {
            return Err(format!(
                "{host} runs ply {ours} (protocol {}), this window is ply {} (protocol {}): install the same release on both",
                self.protocol, hello.version, hello.protocol_version
            ));
        }
        let Ok(sock_meta) = std::fs::metadata(&self.socket) else {
            return Err(self.no_plyd());
        };
        let older = || {
            format!(
                "{host} runs a plyd older than ply {ours} (it publishes no version): type `upgrade` in a ply window on {host}, then attach again"
            )
        };
        match read_version(&self.version_file) {
            // Written by the daemon that bound this socket, or by one a
            // swap put in its place (which keeps the socket): never older
            // than the socket. One older was left by a daemon that is
            // gone, under one that publishes nothing.
            Some((v, p, at))
                if sock_meta
                    .modified()
                    .is_ok_and(|bound| at.is_some_and(|at| at >= bound)) =>
            {
                if v != *ours || p != self.protocol {
                    return Err(format!(
                        "{host} runs plyd {v} under ply {ours}: type `upgrade` in a ply window on {host}, then attach again"
                    ));
                }
            }
            // Nothing to go by: a plyd from before the version file, or
            // none (a socket left by one that was killed). Connecting
            // tells them apart and sends nothing.
            _ => {
                return match UnixStream::connect(&self.socket).await {
                    Ok(_) => Err(older()),
                    Err(_) => Err(self.no_plyd()),
                };
            }
        }
        UnixStream::connect(&self.socket)
            .await
            .map_err(|_| self.no_plyd())
    }
}

/// `"<version> <protocol>"` from the version file, and when it was
/// written.
fn read_version(path: &std::path::Path) -> Option<(String, u32, Option<SystemTime>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut words = text.split_whitespace();
    let v = words.next()?.to_string();
    let p = words.next()?.parse().ok()?;
    let at = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    Some((v, p, at))
}

/// This machine's name, without macOS's `.local`.
fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: a valid buffer of the length given; gethostname writes at
    // most that many bytes.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
    match (rc, name.strip_suffix(".local")) {
        (0, Some(short)) if !short.is_empty() => short.to_string(),
        (0, None) if !name.is_empty() => name,
        _ => "this host".into(),
    }
}

/// The client's first frame, as its bytes (forwarded unchanged) and as a
/// message. `Err(None)`: the client went before saying anything.
async fn read_hello<R: AsyncRead + Unpin>(r: &mut R) -> Result<(Vec<u8>, Hello), Option<String>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.map_err(|_| None)?;
    let n = u32::from_be_bytes(len) as usize;
    if n > HELLO_MAX {
        return Err(Some("expected Hello as first message".into()));
    }
    let mut frame = Vec::with_capacity(4 + n);
    frame.extend_from_slice(&len);
    frame.resize(4 + n, 0);
    r.read_exact(&mut frame[4..]).await.map_err(|_| None)?;
    match ply_protocol::decode::<ClientMsg>(&frame[4..]) {
        Ok(ClientMsg::Hello(h)) => Ok((frame, h)),
        _ => Err(Some("expected Hello as first message".into())),
    }
}

/// Serve one client on `input` / `output` (ssh's stdin and stdout): the
/// gate, then the pipe until either side closes. The exit code.
pub async fn serve<R, W>(gate: &Gate, mut input: R, mut output: W) -> i32
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (frame, hello) = match read_hello(&mut input).await {
        Ok(h) => h,
        Err(None) => return 1,
        Err(Some(why)) => {
            let _ = write_frame(&mut output, &ServerMsg::Error(why)).await;
            return 1;
        }
    };
    let sock = match gate.admit(&hello).await {
        Ok(s) => s,
        Err(why) => {
            let _ = write_frame(&mut output, &ServerMsg::Error(why)).await;
            return 1;
        }
    };
    let (mut sr, mut sw) = sock.into_split();
    if sw.write_all(&frame).await.is_err() {
        return 1;
    }
    // Bytes both ways, no framing of our own. Either side closing ends
    // it: the window gone (stdin closed) or plyd gone (the socket).
    let up = async {
        let _ = tokio::io::copy(&mut input, &mut sw).await;
        let _ = sw.shutdown().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut sr, &mut output).await;
        let _ = output.flush().await;
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
    0
}

/// `ply __bridge`, on stdin and stdout. Its stderr is what a window shows
/// when ssh ends before plyd answers, so it says nothing else there.
pub fn main() -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("ply __bridge: {e}");
            return 1;
        }
    };
    let code = rt.block_on(serve(
        &Gate::here(),
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    // stdin's read sits on a blocking thread that only the next byte
    // would end; don't wait for it.
    rt.shutdown_background();
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Daemon;
    use ply_protocol::{PaneId, read_frame};
    use std::time::Duration;
    use tokio::io::DuplexStream;

    fn gate(d: &Daemon) -> Gate {
        Gate {
            host: "testhost".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol: PROTOCOL_VERSION,
            socket: d.sock(),
            version_file: d.version_file(),
        }
    }

    /// A window's end of a bridge served in this process over a pipe pair
    /// (what ssh's stdin and stdout are), and the bridge's task.
    struct Bridged {
        r: tokio::io::ReadHalf<DuplexStream>,
        w: tokio::io::WriteHalf<DuplexStream>,
        task: tokio::task::JoinHandle<i32>,
    }

    fn bridge(g: &Gate) -> Bridged {
        let (window, far) = tokio::io::duplex(64 * 1024);
        let (fr, fw) = tokio::io::split(far);
        let g = g.clone();
        let task = tokio::spawn(async move { serve(&g, fr, fw).await });
        let (r, w) = tokio::io::split(window);
        Bridged { r, w, task }
    }

    async fn hello_through(g: &Gate, version: &str, protocol: u32) -> (Bridged, ServerMsg) {
        let mut b = bridge(g);
        write_frame(
            &mut b.w,
            &ClientMsg::Hello(Hello {
                version: version.into(),
                protocol_version: protocol,
            }),
        )
        .await
        .unwrap();
        let reply = read_frame::<_, ServerMsg>(&mut b.r).await.expect("a reply");
        (b, reply)
    }

    /// The pane of `session`, attached on a fresh direct connection: the
    /// daemon is still the one it was, and still has its shell.
    async fn pane_of(d: &Daemon, session: &str) -> PaneId {
        let mut c = d.client().await;
        c.send(&ClientMsg::Attach {
            session: session.into(),
            cols: 80,
            rows: 24,
        })
        .await;
        c.attached().await
    }

    /// The gate: a window of another release, or of another protocol,
    /// gets an `Error` naming both releases, and the daemon never hears
    /// of it — same pid, same session, same pane. Forwarded, the first
    /// `Hello` would make this daemon persist and exit.
    #[tokio::test]
    async fn bridge_refuses_other_release() {
        let mut d = Daemon::start("b1").await;
        let ours = env!("CARGO_PKG_VERSION");
        let run = async {
            let pane = pane_of(&d, "keep").await;
            let g = gate(&d);
            let (b, other_release) = hello_through(&g, "0.0.0-other", PROTOCOL_VERSION).await;
            let code_release = b.task.await.unwrap();
            let (b, other_protocol) = hello_through(&g, ours, PROTOCOL_VERSION + 1).await;
            let code_protocol = b.task.await.unwrap();
            // Give a daemon that was told anything time to act on it.
            tokio::time::sleep(Duration::from_millis(500)).await;
            (
                pane,
                other_release,
                code_release,
                other_protocol,
                code_protocol,
            )
        };
        let (before, other_release, code_release, other_protocol, code_protocol) =
            tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        // First what matters most: the daemon, and its shells, are there.
        assert!(d.alive(), "the daemon stepped aside; log:\n{}", d.log());
        match other_release {
            ServerMsg::Error(e) => assert_eq!(
                e,
                format!(
                    "testhost runs ply {ours}, this window is ply 0.0.0-other: install the same release on both"
                )
            ),
            other => panic!("expected Error, got {other:?}"),
        }
        assert_eq!(code_release, 1);
        match other_protocol {
            ServerMsg::Error(e) => {
                assert!(e.contains(&format!("protocol {PROTOCOL_VERSION}")), "{e}");
                assert!(
                    e.contains(&format!("protocol {}", PROTOCOL_VERSION + 1)),
                    "{e}"
                );
            }
            other => panic!("expected Error, got {other:?}"),
        }
        assert_eq!(code_protocol, 1);
        let after = tokio::time::timeout(Duration::from_secs(10), pane_of(&d, "keep"))
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert_eq!(before, after, "the session's pane changed");
    }

    /// The gate's other half: a running plyd of another release than this
    /// `ply` (installed since, not swapped to), or one too old to say,
    /// or none at all, is refused without a word to it.
    #[tokio::test]
    async fn bridge_refuses_stale_daemon() {
        let mut d = Daemon::start("b2").await;
        let run = async {
            let pane = pane_of(&d, "keep").await;
            let g = gate(&d);
            let ours = env!("CARGO_PKG_VERSION");
            let refused = |reply: ServerMsg| match reply {
                ServerMsg::Error(e) => e,
                other => panic!("expected Error, got {other:?}"),
            };

            // The file names another release.
            std::fs::write(d.version_file(), format!("0.0.1 {PROTOCOL_VERSION}\n")).unwrap();
            let e = refused(hello_through(&g, ours, PROTOCOL_VERSION).await.1);
            assert_eq!(
                e,
                format!(
                    "testhost runs plyd 0.0.1 under ply {ours}: type `upgrade` in a ply window on testhost, then attach again"
                )
            );
            // Same release, other protocol (a dev build).
            std::fs::write(d.version_file(), format!("{ours} 1\n")).unwrap();
            refused(hello_through(&g, ours, PROTOCOL_VERSION).await.1);

            // No file: a plyd from before it.
            std::fs::remove_file(d.version_file()).unwrap();
            let e = refused(hello_through(&g, ours, PROTOCOL_VERSION).await.1);
            assert!(e.contains("older than ply"), "{e}");

            // The right line, but older than the socket: left by a plyd
            // that is gone, under one that publishes nothing.
            std::fs::write(d.version_file(), format!("{ours} {PROTOCOL_VERSION}\n")).unwrap();
            let past = SystemTime::now() - Duration::from_secs(3600);
            std::fs::File::options()
                .write(true)
                .open(d.version_file())
                .unwrap()
                .set_modified(past)
                .unwrap();
            let e = refused(hello_through(&g, ours, PROTOCOL_VERSION).await.1);
            assert!(e.contains("older than ply"), "{e}");

            // No daemon at all: a socket path with nothing on it.
            let none = Gate {
                socket: d.dir.join("ply/nothing"),
                ..g.clone()
            };
            let e = refused(hello_through(&none, ours, PROTOCOL_VERSION).await.1);
            assert_eq!(
                e,
                "no plyd running on testhost (open ply there once to start it)"
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
            (pane, pane_of(&d, "keep").await)
        };
        let (before, after) = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert!(d.alive(), "the daemon was disturbed; log:\n{}", d.log());
        assert_eq!(before, after);
    }

    /// Bytes read, for the bandwidth comparison.
    struct Counting<R> {
        inner: R,
        n: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for Counting<R> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let before = buf.filled().len();
            let r = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
            self.n.fetch_add(
                buf.filled().len() - before,
                std::sync::atomic::Ordering::Relaxed,
            );
            r
        }
    }

    /// Read frames until `pane`'s output holds `needle`; the output seen.
    async fn output_until<R: AsyncRead + Unpin>(r: &mut R, pane: PaneId, needle: &str) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            match read_frame::<_, ServerMsg>(r).await.expect("frame") {
                ServerMsg::PaneOutput { pane: p, bytes }
                | ServerMsg::PaneReplay { pane: p, bytes }
                    if p == pane =>
                {
                    out.extend_from_slice(&bytes);
                    if out.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                        return out;
                    }
                }
                _ => {}
            }
        }
    }

    /// Let in, the bridge is the protocol unchanged: attach, type, see the
    /// output, and the session list a direct client gets. And no framing
    /// of its own: a bulk output costs the same bytes on the wire through
    /// the bridge as straight from the socket.
    #[tokio::test]
    async fn bridge_round_trip() {
        let d = Daemon::start("b3").await;
        let run = async {
            let g = gate(&d);
            let (mut b, reply) =
                hello_through(&g, env!("CARGO_PKG_VERSION"), PROTOCOL_VERSION).await;
            assert!(matches!(reply, ServerMsg::Hello(_)), "got {reply:?}");
            write_frame(
                &mut b.w,
                &ClientMsg::Attach {
                    session: "rt".into(),
                    cols: 80,
                    rows: 24,
                },
            )
            .await
            .unwrap();
            let pane = loop {
                if let ServerMsg::Attached { layout, .. } = read_frame(&mut b.r).await.unwrap() {
                    break layout.focused;
                }
            };
            write_frame(
                &mut b.w,
                &ClientMsg::SendInput {
                    pane,
                    bytes: b"printf 'PLY%s\\n' MARKER\n".to_vec(),
                },
            )
            .await
            .unwrap();
            output_until(&mut b.r, pane, "PLYMARKER").await;

            // The same list as a direct client's.
            let names = |l: &[ply_protocol::SessionInfo]| {
                let mut v: Vec<(String, u32)> =
                    l.iter().map(|s| (s.name.clone(), s.pane_count)).collect();
                v.sort();
                v
            };
            write_frame(&mut b.w, &ClientMsg::ListSessions)
                .await
                .unwrap();
            let bridged = loop {
                if let ServerMsg::Sessions(l) = read_frame(&mut b.r).await.unwrap() {
                    break l;
                }
            };
            let mut direct = d.client().await;
            direct.send(&ClientMsg::ListSessions).await;
            let straight = loop {
                if let ServerMsg::Sessions(l) = direct.next().await {
                    break l;
                }
            };
            assert_eq!(names(&bridged), names(&straight));
            assert!(names(&bridged).iter().any(|(n, _)| n == "rt"));

            // Bulk output, seen by both at once: the direct client
            // attached to the same session, each counting wire bytes.
            let n_bridge = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let n_direct = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            direct
                .send(&ClientMsg::Attach {
                    session: "rt".into(),
                    cols: 80,
                    rows: 24,
                })
                .await;
            direct.attached().await;
            let mut rb = Counting {
                inner: b.r,
                n: n_bridge.clone(),
            };
            let (dr, _dw) = direct.into_halves();
            let mut rd = Counting {
                inner: dr,
                n: n_direct.clone(),
            };
            write_frame(
                &mut b.w,
                &ClientMsg::SendInput {
                    pane,
                    bytes: b"seq 1 200000; printf 'PLY%s\\n' BULK\n".to_vec(),
                },
            )
            .await
            .unwrap();
            let (ob, od) = tokio::join!(
                output_until(&mut rb, pane, "PLYBULK"),
                output_until(&mut rd, pane, "PLYBULK")
            );
            let (wb, wd) = (
                n_bridge.load(std::sync::atomic::Ordering::Relaxed),
                n_direct.load(std::sync::atomic::Ordering::Relaxed),
            );
            eprintln!(
                "seq 1 200000: pane bytes {} via bridge, {} direct; wire bytes {wb} via bridge, {wd} direct",
                ob.len(),
                od.len()
            );
            // Both saw the same stream (a few frames' worth of slack for
            // where each started counting).
            let (lo, hi) = (wb.min(wd) as f64, wb.max(wd) as f64);
            assert!(hi / lo < 1.05, "bridge {wb} B vs direct {wd} B");
        };
        tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
    }
}
