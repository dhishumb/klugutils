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
//! client's `Hello` never reaches plyd. The gate reads the release and
//! protocol the running plyd publishes beside its socket (`<run>/version`)
//! and lets in a client of the same *protocol*, whatever its release: the
//! frames past the handshake are the protocol's, and two computers updated
//! on different days would otherwise refuse each other most of the time.
//! plyd is then greeted with a `Hello` of its own release, so it never
//! sees another one. Every refusal is one `ServerMsg::Error` frame, then
//! exit 1. The bridge never starts a daemon either: none running is a
//! refusal too.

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
        no_plyd(&self.host)
    }

    /// A client of another protocol than the running plyd's: both sides
    /// named, and which one to update. A window whose protocol is this
    /// host's installed `ply`'s, ahead of the plyd still running, needs
    /// only that plyd to move onto it.
    fn other_protocol(&self, hello: &Hello, dv: &str, dp: u32) -> String {
        let host = &self.host;
        let (cv, cp) = (&hello.version, hello.protocol_version);
        if cp > dp && cp == self.protocol {
            return format!(
                "{host} runs plyd {dv} (protocol {dp}) under ply {} (protocol {cp}), which matches this computer: type `upgrade` in a ply window on {host}, then try again",
                self.version
            );
        }
        let sides = format!(
            "{host} runs ply {dv} (protocol {dp}) and this computer ply {cv} (protocol {cp})"
        );
        if cp < dp {
            format!("{sides}: update ply here (./klug update), then try again")
        } else {
            format!("{sides}: update ply on {host} (./klug update there), then try again")
        }
    }

    /// The socket to plyd and the `Hello` to greet it with (its own
    /// release and protocol, as it published them), or why this client
    /// may not have it. Nothing is sent to plyd here.
    pub async fn admit(&self, hello: &Hello) -> Result<(UnixStream, Hello), String> {
        let host = &self.host;
        let ours = &self.version;
        let Ok(sock_meta) = std::fs::metadata(&self.socket) else {
            return Err(self.no_plyd());
        };
        let older = || {
            format!(
                "{host} runs a plyd older than ply {ours} (it publishes no version): type `upgrade` in a ply window on {host}, then attach again"
            )
        };
        let (v, p) = match read_version(&self.version_file) {
            // Written by the daemon that bound this socket, or by one a
            // swap put in its place (which keeps the socket): never older
            // than the socket. One older was left by a daemon that is
            // gone, under one that publishes nothing. Only a line this
            // fresh is plyd's own word on its release, and that word is
            // what it is greeted with: a stale one could name another
            // release and make it step aside.
            Some((v, p, at))
                if sock_meta
                    .modified()
                    .is_ok_and(|bound| at.is_some_and(|at| at >= bound)) =>
            {
                (v, p)
            }
            // Nothing to go by: a plyd from before the version file, one
            // starting (bound, not yet published), or none (a socket left
            // by one that was killed). Connecting tells them apart and
            // sends nothing.
            _ => {
                return match UnixStream::connect(&self.socket).await {
                    Ok(_) => Err(older()),
                    Err(_) => Err(self.no_plyd()),
                };
            }
        };
        if hello.protocol_version != p {
            return Err(self.other_protocol(hello, &v, p));
        }
        let sock = UnixStream::connect(&self.socket)
            .await
            .map_err(|_| self.no_plyd())?;
        Ok((
            sock,
            Hello {
                version: v,
                protocol_version: p,
            },
        ))
    }
}

/// The refusal when no plyd answers on `host`. A remote window that was
/// attached waits a while on it (`remote::waits_for_daemon`): it is also
/// what a plyd restarting reads as.
pub fn no_plyd(host: &str) -> String {
    format!("no plyd running on {host} (open ply there once to start it)")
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

/// The client's first frame, which must be its `Hello`. `Err(None)`: the
/// client went before saying anything.
async fn read_hello<R: AsyncRead + Unpin>(r: &mut R) -> Result<Hello, Option<String>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.map_err(|_| None)?;
    let n = u32::from_be_bytes(len) as usize;
    if n > HELLO_MAX {
        return Err(Some("expected Hello as first message".into()));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body).await.map_err(|_| None)?;
    match ply_protocol::decode::<ClientMsg>(&body) {
        Ok(ClientMsg::Hello(h)) => Ok(h),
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
    let hello = match read_hello(&mut input).await {
        Ok(h) => h,
        Err(None) => return 1,
        Err(Some(why)) => {
            let _ = write_frame(&mut output, &ServerMsg::Error(why)).await;
            return 1;
        }
    };
    let (sock, as_daemon) = match gate.admit(&hello).await {
        Ok(s) => s,
        Err(why) => {
            let _ = write_frame(&mut output, &ServerMsg::Error(why)).await;
            return 1;
        }
    };
    let (mut sr, mut sw) = sock.into_split();
    // plyd's own release, never the client's: the protocol matched, and
    // another release would make it step aside.
    if write_frame(&mut sw, &ClientMsg::Hello(as_daemon))
        .await
        .is_err()
    {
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

    /// The shell behind `pane` in session `session`, by its pid, asked on a
    /// fresh direct connection: the same pid before and after is the same
    /// shell, never one a restarted daemon started again.
    async fn shell_of(d: &Daemon, session: &str) -> (PaneId, String) {
        let mut c = d.client().await;
        c.send(&ClientMsg::Attach {
            session: session.into(),
            cols: 80,
            rows: 24,
        })
        .await;
        let pane = c.attached().await;
        c.send(&ClientMsg::SendInput {
            pane,
            bytes: b"printf 'PLY%s%s\\n' PID $$\n".to_vec(),
        })
        .await;
        let (mut r, _w) = c.into_halves();
        let mut out = Vec::new();
        loop {
            if let ServerMsg::PaneOutput { pane: p, bytes } = read_frame(&mut r).await.unwrap()
                && p == pane
            {
                out.extend_from_slice(&bytes);
            }
            let s = String::from_utf8_lossy(&out);
            if let Some(i) = s.find("PLYPID") {
                let rest = &s[i + 6..];
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                if !digits.is_empty() && rest[digits.len()..].starts_with(['\r', '\n']) {
                    return (pane, digits);
                }
            }
        }
    }

    /// Same protocol is enough (decision B2): a window of another release
    /// and this protocol is let in, and plyd is greeted as its own
    /// release, so it never steps aside — the same daemon, the same pane,
    /// the same shell. A window of another protocol gets one `Error`
    /// naming both sides and which to update, and plyd hears nothing of
    /// it. Forwarded as the window said it, the first `Hello` would make
    /// this daemon persist and exit.
    #[tokio::test]
    async fn bridge_admits_another_release_of_the_same_protocol() {
        let mut d = Daemon::start("b1").await;
        let ours = env!("CARGO_PKG_VERSION");
        let pid = d.pid();
        let run = async {
            let before = shell_of(&d, "keep").await;
            let g = gate(&d);

            // Another release, the same protocol: in, and served.
            let (mut b, reply) = hello_through(&g, "0.0.0-other", PROTOCOL_VERSION).await;
            match &reply {
                ServerMsg::Hello(h) => assert_eq!(
                    (h.version.as_str(), h.protocol_version),
                    (ours, PROTOCOL_VERSION),
                    "plyd answered as another release"
                ),
                other => panic!("expected Hello, got {other:?}"),
            }
            write_frame(
                &mut b.w,
                &ClientMsg::Attach {
                    session: "keep".into(),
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
            assert_eq!(pane, before.0, "another pane through the bridge");
            write_frame(
                &mut b.w,
                &ClientMsg::SendInput {
                    pane,
                    bytes: b"printf 'PLY%s\\n' OTHER\n".to_vec(),
                },
            )
            .await
            .unwrap();
            output_until(&mut b.r, pane, "PLYOTHER").await;
            drop(b);

            // Another protocol, newer or older: refused, both sides named.
            let (b, newer) = hello_through(&g, "9.0.0", PROTOCOL_VERSION + 1).await;
            let code_newer = b.task.await.unwrap();
            let (b, older) = hello_through(&g, "1.0.0", PROTOCOL_VERSION - 1).await;
            let code_older = b.task.await.unwrap();
            // Give a daemon that was told anything time to act on it.
            tokio::time::sleep(Duration::from_millis(500)).await;
            (before, newer, code_newer, older, code_older)
        };
        let (before, newer, code_newer, older, code_older) =
            tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        // First what matters most: the daemon, and its shells, are there.
        assert!(d.alive(), "the daemon stepped aside; log:\n{}", d.log());
        assert_eq!(d.pid(), pid);
        let p = PROTOCOL_VERSION;
        match newer {
            ServerMsg::Error(e) => assert_eq!(
                e,
                format!(
                    "testhost runs ply {ours} (protocol {p}) and this computer ply 9.0.0 (protocol {}): update ply on testhost (./klug update there), then try again",
                    p + 1
                )
            ),
            other => panic!("expected Error, got {other:?}"),
        }
        assert_eq!(code_newer, 1);
        match older {
            ServerMsg::Error(e) => assert_eq!(
                e,
                format!(
                    "testhost runs ply {ours} (protocol {p}) and this computer ply 1.0.0 (protocol {}): update ply here (./klug update), then try again",
                    p - 1
                )
            ),
            other => panic!("expected Error, got {other:?}"),
        }
        assert_eq!(code_older, 1);
        let after = tokio::time::timeout(Duration::from_secs(10), shell_of(&d, "keep"))
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert_eq!(before, after, "the session's pane or its shell changed");
        assert!(d.alive(), "the daemon stepped aside; log:\n{}", d.log());
    }

    /// The gate's other half, the running plyd: one of another protocol
    /// than the window (an update installed there but not swapped to, or
    /// not installed), one too old to say, one starting, or none at all,
    /// is refused without a word to it. One of another release than this
    /// `ply` but the window's protocol is served, as its own release.
    #[tokio::test]
    async fn bridge_refuses_stale_daemon() {
        let mut d = Daemon::start("b2").await;
        let run = async {
            let pane = pane_of(&d, "keep").await;
            let g = gate(&d);
            let ours = env!("CARGO_PKG_VERSION");
            let p = PROTOCOL_VERSION;
            let refused = |reply: ServerMsg| match reply {
                ServerMsg::Error(e) => e,
                other => panic!("expected Error, got {other:?}"),
            };

            // This host's ply is another release than its plyd (installed
            // since, not swapped to), of the same protocol: served, and
            // plyd greeted as itself.
            let newer_ply = Gate {
                version: "99.0.0".into(),
                ..g.clone()
            };
            match hello_through(&newer_ply, ours, p).await.1 {
                ServerMsg::Hello(h) => assert_eq!(h.version, ours),
                other => panic!("expected Hello, got {other:?}"),
            }
            // This host's ply is of the window's newer protocol, its plyd
            // still of the old one: the plyd has to move onto it.
            let newer_protocol = Gate {
                version: "99.0.0".into(),
                protocol: p + 1,
                ..g.clone()
            };
            assert_eq!(
                refused(hello_through(&newer_protocol, "99.0.0", p + 1).await.1),
                format!(
                    "testhost runs plyd {ours} (protocol {p}) under ply 99.0.0 (protocol {}), which matches this computer: type `upgrade` in a ply window on testhost, then try again",
                    p + 1
                )
            );
            // The file names another protocol than the window's.
            std::fs::write(d.version_file(), format!("{ours} 1\n")).unwrap();
            let e = refused(hello_through(&g, ours, p).await.1);
            assert!(e.contains("(protocol 1)"), "{e}");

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
