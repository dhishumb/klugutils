// Daemon connection task that runs on a dedicated tokio thread and bridges to
// the winit event loop via EventLoopProxy<UserEvent>.
//
// A window's daemon is this machine's plyd on its socket (`Transport::Unix`)
// or another machine's through `ssh <dest> ply __bridge` (`Transport::Ssh`).
// Past the handshake both are the same frames over a boxed read / write
// pair (`Conn`). Everything a window does to *this machine's* daemon —
// start it, stop a stale one, follow it onto another build — is on the
// Unix side only.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use ply_protocol::{ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, read_frame, write_frame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc::UnboundedReceiver;
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;
use crate::remote::Host;

/// Where a window's daemon is.
#[derive(Debug, Clone)]
pub enum Transport {
    /// This machine's plyd on its socket: started if it isn't running,
    /// and followed when it swaps onto another build.
    Unix(PathBuf),
    /// Another machine's, through `ssh <dest> ply __bridge`: never
    /// started, stopped, swapped or followed from here.
    Ssh(Ssh),
}

/// A remote window's way to its daemon.
#[derive(Debug, Clone)]
pub struct Ssh {
    pub host: Host,
    /// The ssh client run: `ssh` on PATH (a test's stand-in otherwise).
    pub program: OsString,
    /// When it tries again after the link dropped.
    pub(crate) pace: Pace,
}

impl Ssh {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            program: "ssh".into(),
            pace: Pace::real(),
        }
    }

    /// What the window pokes to try again now, while the link is down:
    /// a key pressed, the window focused.
    pub fn poke(&self) -> Arc<tokio::sync::Notify> {
        self.pace.poke.clone()
    }
}

/// Time as a remote window's reconnect sees it: tokio's, or a test's,
/// which moves only when slept on.
pub(crate) trait Clock: Send + Sync {
    /// Since some fixed start.
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration)
    -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
}

struct TokioClock(std::time::Instant);

impl Clock for TokioClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(
        &self,
        d: Duration,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(tokio::time::sleep(d))
    }
}

/// A remote window's reconnect schedule and what can hurry it.
#[derive(Clone)]
pub(crate) struct Pace {
    clock: Arc<dyn Clock>,
    /// Stop after this long without the host.
    give_up: Duration,
    /// The window says: try now (no sooner than [`POKE_MIN`] after the
    /// last try).
    poke: Arc<tokio::sync::Notify>,
}

impl std::fmt::Debug for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pace")
            .field("give_up", &self.give_up)
            .finish_non_exhaustive()
    }
}

impl Pace {
    fn real() -> Self {
        Self {
            clock: Arc::new(TokioClock(std::time::Instant::now())),
            give_up: REMOTE_GIVE_UP,
            poke: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

type Reader = Box<dyn AsyncRead + Unpin + Send>;
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

/// A greeted connection to a daemon, either kind.
pub(crate) struct Conn {
    reader: Reader,
    writer: Writer,
    /// The ssh process behind a remote one.
    ssh: Option<SshChild>,
}

impl Conn {
    fn unix(stream: UnixStream) -> Self {
        let (r, w) = stream.into_split();
        Self {
            reader: Box::new(r),
            writer: Box::new(w),
            ssh: None,
        }
    }

    /// One request and its reply: a connection that never attached hears
    /// nothing else (`ply ls --host`, `ply send --host`, …).
    pub(crate) async fn ask(
        &mut self,
        msg: &ClientMsg,
    ) -> std::result::Result<ServerMsg, ply_protocol::ProtocolError> {
        write_frame(&mut self.writer, msg).await?;
        read_frame(&mut self.reader).await
    }

    /// Close it; a remote one's ssh is stopped and reaped.
    pub(crate) async fn close(mut self) {
        let _ = self.writer.shutdown().await;
        if let Some(ssh) = self.ssh.take() {
            ssh.end().await;
        }
    }
}

/// What of ssh's stderr is kept: what a window says when ssh ends before
/// plyd answers, and what tells a refusal from the network (a changed
/// host key's banner runs past a kilobyte before the line that says so).
/// The rest is read and dropped, so ssh never blocks on a full pipe and
/// nothing grows.
const SSH_STDERR_KEEP: usize = 4096;

/// How long a remote attempt may take: ssh's connect and auth, the
/// bridge's start and plyd's `Hello`, over a slow link.
const REMOTE_ANSWER: Duration = Duration::from_secs(20);

/// A remote window stops trying after a day without its host, and says
/// so: nothing a window holds is kept a day unused.
const REMOTE_GIVE_UP: Duration = Duration::from_secs(24 * 60 * 60);

/// The ssh process behind a remote connection.
pub(crate) struct SshChild {
    child: tokio::process::Child,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_task: tokio::task::JoinHandle<()>,
}

impl SshChild {
    /// Stop it if it hasn't stopped, and reap it, within a bound: one ssh
    /// at a time, none left behind.
    async fn end(mut self) {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        self.stderr_task.abort();
    }

    /// Why it ended before plyd answered, from its exit status and what it
    /// wrote on stderr once it has gone (each wait bounded), and whether
    /// another try could help.
    async fn failure(&mut self, host: &Host) -> Refused {
        let code = match tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await {
            Ok(Ok(status)) => status.code(),
            _ => None,
        };
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut self.stderr_task).await;
        let said = self.stderr.lock().map(|b| b.clone()).unwrap_or_default();
        match crate::remote::ssh_failure(host, code, &String::from_utf8_lossy(&said)) {
            (crate::remote::Again::Never, why) => Refused::Final(why),
            (crate::remote::Again::Later, why) => Refused::Retry(why),
        }
    }
}

/// Read ssh's stderr to its end, keeping the first [`SSH_STDERR_KEEP`]
/// bytes.
async fn keep_stderr(mut err: tokio::process::ChildStderr, kept: Arc<Mutex<Vec<u8>>>) {
    let mut buf = [0u8; 1024];
    loop {
        let n = match err.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        if let Ok(mut k) = kept.lock() {
            let room = SSH_STDERR_KEEP.saturating_sub(k.len());
            k.extend_from_slice(&buf[..n.min(room)]);
        }
    }
}

/// Run `ssh … <dest> ply __bridge`, its stdin and stdout the connection.
fn open_ssh(ssh: &Ssh) -> std::result::Result<Conn, String> {
    let mut child = tokio::process::Command::new(&ssh.program)
        .args(crate::remote::ssh_args(&ssh.host))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("can't run ssh: {e}"))?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("ssh started without its pipes".into());
    };
    let kept = Arc::new(Mutex::new(Vec::new()));
    let stderr_task = tokio::spawn(keep_stderr(stderr, kept.clone()));
    Ok(Conn {
        reader: Box::new(stdout),
        writer: Box::new(stdin),
        ssh: Some(SshChild {
            child,
            stderr: kept,
            stderr_task,
        }),
    })
}

/// How a remote attempt didn't get through.
#[derive(Debug)]
pub(crate) enum Refused {
    /// An answer, and it won't change: another protocol, no plyd there,
    /// no `ply` there, ssh refused this machine or its host key. Said
    /// once; never asked again — except no plyd there, which a window
    /// that was attached waits on a while (`reconnect_ssh`).
    Final(String),
    /// No answer (ssh couldn't connect, the link dropped): worth another
    /// try when reconnecting, on the slowing schedule.
    Retry(String),
}

/// One ssh, one `Hello` through the bridge: the connection and the
/// daemon's release, or why not. The bridge lets in a window of the
/// remote daemon's protocol and greets the daemon as its own release, so
/// `VersionMismatch` can't come back; a refusal is never answered with a
/// second `Hello` on the same ssh.
pub(crate) async fn ssh_hello(ssh: &Ssh) -> std::result::Result<(Conn, String), Refused> {
    let mut conn = open_ssh(ssh).map_err(Refused::Final)?;
    let dest = &ssh.host.dest;
    let reply = tokio::time::timeout(REMOTE_ANSWER, async {
        write_frame(&mut conn.writer, &our_hello()).await?;
        read_frame::<_, ServerMsg>(&mut conn.reader).await
    })
    .await;
    let refused = match reply {
        Ok(Ok(ServerMsg::Hello(h))) => return Ok((conn, h.version)),
        Ok(Ok(ServerMsg::Error(e))) => Refused::Final(e),
        Ok(Ok(ServerMsg::VersionMismatch { daemon, client })) => Refused::Final(format!(
            "{dest}'s plyd {daemon} refused ply {client}: update the older one (./klug update), then try again"
        )),
        Ok(Ok(_)) => Refused::Final(format!("{dest} answered something other than Hello")),
        Ok(Err(_)) => match conn.ssh.as_mut() {
            Some(child) => child.failure(&ssh.host).await,
            None => Refused::Retry(format!("ssh {dest} ended")),
        },
        Err(_) => Refused::Retry(format!(
            "{dest} did not answer within {} s",
            REMOTE_ANSWER.as_secs()
        )),
    };
    conn.close().await;
    Err(refused)
}

/// `ply attach --host` typed in a terminal: one ssh and one `Hello`
/// before any window opens, so what stops it is said in that terminal.
/// The bridge has checked the release before the daemon heard anything;
/// the connection is then closed without attaching.
pub fn preflight(host: &Host) -> std::result::Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start: {e}"))?;
    rt.block_on(async {
        match ssh_hello(&Ssh::new(host.clone())).await {
            Ok((conn, _)) => {
                conn.close().await;
                Ok(())
            }
            Err(Refused::Final(why) | Refused::Retry(why)) => Err(why),
        }
    })
}

fn our_hello() -> ClientMsg {
    hello_as(env!("CARGO_PKG_VERSION"))
}

/// A `Hello` from release `version`: ours, or in a test another's.
fn hello_as(version: &str) -> ClientMsg {
    ClientMsg::Hello(Hello {
        version: version.into(),
        protocol_version: PROTOCOL_VERSION,
    })
}

/// How long ⌘o waits on each `[remote] hosts` entry for its sessions.
pub const REMOTE_LIST_WITHIN: Duration = Duration::from_secs(2);

/// What one host said to ⌘o within its bound.
#[derive(Debug)]
pub enum Listing {
    Sessions(Vec<ply_protocol::SessionInfo>),
    /// It said why not (ssh refused, no plyd there, another protocol).
    Unreachable(String),
    /// Nothing within the bound.
    Silent,
}

/// The sessions of `ssh`'s plyd for ⌘o: one ssh through the bridge (the
/// same gate as a remote window's, so that plyd is never asked to
/// restart, step aside or exit), one `ListSessions`, all within
/// `within`. Whatever happens, ssh is then stopped and reaped (bounded,
/// `SshChild::end`): nothing is left running behind a picker.
pub async fn list_within(ssh: &Ssh, within: Duration) -> Listing {
    list_within_as(ssh, within, env!("CARGO_PKG_VERSION")).await
}

/// [`list_within`] on a thread of its own, its answer handed to `told`:
/// the picker is up at once and its rows arrive when they do. The thread
/// ends within `within` plus ssh's reaping (`SshChild::end`, 2 s), the
/// answer given or not.
pub fn spawn_list(
    ssh: Ssh,
    within: Duration,
    told: impl FnOnce(Listing) + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("ply-remote-ls".into())
        .spawn(move || {
            let listing = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(list_within(&ssh, within)),
                Err(e) => Listing::Unreachable(format!("can't start: {e}")),
            };
            told(listing);
        })
}

pub(crate) async fn list_within_as(ssh: &Ssh, within: Duration, version: &str) -> Listing {
    let mut conn = match open_ssh(ssh) {
        Ok(c) => c,
        Err(why) => return Listing::Unreachable(why),
    };
    let dest = ssh.host.dest.clone();
    let deadline = tokio::time::Instant::now() + within;
    let said = tokio::time::timeout_at(deadline, async {
        write_frame(&mut conn.writer, &hello_as(version)).await?;
        let listing = match read_frame::<_, ServerMsg>(&mut conn.reader).await? {
            ServerMsg::Hello(_) => match conn.ask(&ClientMsg::ListSessions).await? {
                ServerMsg::Sessions(list) => Listing::Sessions(list),
                ServerMsg::Error(e) => Listing::Unreachable(e),
                _ => Listing::Unreachable(format!("{dest} answered something other than sessions")),
            },
            ServerMsg::Error(e) => Listing::Unreachable(e),
            ServerMsg::VersionMismatch { daemon, client } => {
                Listing::Unreachable(format!("its plyd {daemon} refused ply {client}"))
            }
            _ => Listing::Unreachable(format!("{dest} answered something other than Hello")),
        };
        Ok::<_, ply_protocol::ProtocolError>(listing)
    })
    .await;
    let listing = match said {
        Ok(Ok(l)) => l,
        // The link ended before plyd answered: ssh says why, if it does
        // so within the bound.
        Ok(Err(_)) => match conn.ssh.as_mut() {
            Some(child) => {
                match tokio::time::timeout_at(deadline, child.failure(&ssh.host)).await {
                    Ok(Refused::Final(why) | Refused::Retry(why)) => Listing::Unreachable(why),
                    Err(_) => Listing::Silent,
                }
            }
            None => Listing::Unreachable(format!("ssh {dest} ended")),
        },
        Err(_) => Listing::Silent,
    };
    conn.close().await;
    listing
}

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
async fn reconnect_unix(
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

/// A remote window's first wait after the link dropped.
const REMOTE_FIRST_WAIT: Duration = Duration::from_millis(500);
/// For its first minute down it tries at least every 5 s: a laptop
/// waking or changing networks is the usual case, back in seconds.
const REMOTE_FAST_FOR: Duration = Duration::from_secs(60);
const REMOTE_FAST_MAX: Duration = Duration::from_secs(5);
/// After that, no more than once a minute: a host that is off stays off
/// for a while, and each try is an ssh to it.
const REMOTE_SLOW_MAX: Duration = Duration::from_secs(60);
/// A key in the window tries now, but no sooner than this after the
/// last try: a held key is not an ssh per repeat.
const POKE_MIN: Duration = Duration::from_secs(1);
/// How long a window that was attached waits for a remote plyd that
/// isn't running: a `restart now` there is back in seconds, a reboot in
/// a minute or two. Longer, and nobody is starting it.
pub(crate) const DAEMON_WAIT: Duration = Duration::from_secs(2 * 60);

/// Why a remote window's reconnect attempt didn't get through, as it
/// tries again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Down<'a> {
    /// No answer: the network, most likely.
    Link(&'a str),
    /// The host answered, but no plyd is serving there: it is restarting,
    /// or stopped. Waited on for [`DAEMON_WAIT`].
    Daemon(&'a str),
}

/// The wait before a remote window's next reconnect attempt, after
/// waiting `prev` (none yet: the first), the link down for `down_for`:
/// 0.5 s doubling to 5 s for the first minute, then doubling to a minute.
fn remote_delay(prev: Option<Duration>, down_for: Duration) -> Duration {
    match prev {
        None => REMOTE_FIRST_WAIT,
        Some(p) if down_for < REMOTE_FAST_FOR => (p * 2).min(REMOTE_FAST_MAX),
        Some(p) => (p * 2).min(REMOTE_SLOW_MAX),
    }
}

/// Find a remote daemon again after the link dropped, and re-attach.
/// Never anything but the bridge: no daemon is started or stopped from
/// here. A refusal (another protocol, ssh refusing this machine or the
/// host's key) is final: one ssh and no more. No answer is tried again on
/// [`remote_delay`]'s schedule, `retrying` told why each time, until
/// [`Pace::give_up`]. No plyd there — what a plyd restarting cold looks
/// like — is waited on, at the first minute's pace, for [`DAEMON_WAIT`]
/// from the first time it is said; each try is a login that succeeds, so
/// it costs the host nothing it would count against this machine.
async fn reconnect_ssh(
    ssh: &Ssh,
    target: &Reattach,
    retrying: &(dyn Fn(Down<'_>) + Send + Sync),
) -> std::result::Result<(Conn, String), Lost> {
    let pace = &ssh.pace;
    let start = pace.clock.now();
    let mut last: String;
    let mut delay = None;
    let mut tried_at: Option<Duration> = None;
    // When the host first said it has no plyd, in this episode.
    let mut absent_since: Option<Duration> = None;
    loop {
        // Waiting for a plyd: as often as in the first minute down,
        // whenever that was — but only while waiting for one. The
        // network after that is back on its own slowing schedule.
        let now = pace.clock.now();
        let down_for = match absent_since {
            Some(since) if now.saturating_sub(since) < DAEMON_WAIT => Duration::ZERO,
            _ => now.saturating_sub(start),
        };
        let wait = remote_delay(delay, down_for);
        delay = Some(wait);
        tokio::select! {
            biased;
            () = pace.poke.notified() => {
                // Asked to try now: once a second at most.
                let since = tried_at.map(|t| pace.clock.now().saturating_sub(t));
                if let Some(s) = since.filter(|s| *s < POKE_MIN) {
                    pace.clock.sleep(POKE_MIN - s).await;
                }
            }
            () = pace.clock.sleep(wait) => {}
        }
        let attempt = ssh_hello(ssh).await;
        let now = pace.clock.now();
        tried_at = Some(now);
        match attempt {
            Ok((mut conn, daemon)) => {
                match write_frame(&mut conn.writer, &target.first_msg()).await {
                    Ok(()) => return Ok((conn, daemon)),
                    Err(e) => {
                        conn.close().await;
                        last = e.to_string();
                        retrying(Down::Link(&last));
                    }
                }
            }
            Err(Refused::Final(why)) if crate::remote::waits_for_daemon(&why) => {
                let since = *absent_since.get_or_insert(now);
                if now.saturating_sub(since) >= DAEMON_WAIT {
                    return Err(Lost::plain(anyhow::anyhow!(
                        "{why}; waited {} minutes for it to start again; close this window and attach again",
                        DAEMON_WAIT.as_secs() / 60
                    )));
                }
                retrying(Down::Daemon(&why));
                last = why;
            }
            Err(Refused::Final(why)) => return Err(Lost::plain(anyhow::anyhow!(why))),
            Err(Refused::Retry(why)) => {
                retrying(Down::Link(&why));
                last = why;
            }
        }
        if pace.clock.now().saturating_sub(start) >= pace.give_up {
            break;
        }
    }
    Err(Lost::plain(anyhow::anyhow!(
        "no answer for {} ({last}); close this window and attach again",
        if pace.give_up >= REMOTE_GIVE_UP {
            "a day".to_string()
        } else {
            format!("{} minutes", pace.give_up.as_secs() / 60)
        }
    )))
}

pub async fn run(
    proxy: EventLoopProxy<UserEvent>,
    commands: UnboundedReceiver<ClientMsg>,
    initial_cols: u16,
    initial_rows: u16,
    launch: Launch,
    auto_attach: bool,
    transport: Transport,
) -> Result<()> {
    let post = move |e: UserEvent| proxy.send_event(e).is_ok();
    drive(
        post,
        commands,
        initial_cols,
        initial_rows,
        launch,
        auto_attach,
        transport,
    )
    .await
}

/// The connection's life: connect, attach, pump frames both ways, and
/// find the daemon again when it drops. `post` hands an event to the
/// window and says whether the window is still there.
async fn drive<P>(
    post: P,
    mut commands: UnboundedReceiver<ClientMsg>,
    initial_cols: u16,
    initial_rows: u16,
    launch: Launch,
    auto_attach: bool,
    transport: Transport,
) -> Result<()>
where
    P: Fn(UserEvent) -> bool + Clone + Send + Sync + 'static,
{
    let (mut conn, session, attached) = match &transport {
        Transport::Unix(_) => {
            let mut stream = connect_and_handshake().await?;
            // Attach (or create) the named session immediately — or,
            // without auto-attach, ask for the session list so the picker
            // can populate; the app sends `ClientMsg::Attach` itself once
            // the user confirms. A bare launch chooses and attaches in one
            // step, under the lock other windows starting now wait on.
            let (session, attached) = match launch {
                Launch::Bare(base) if auto_attach => {
                    let p = post.clone();
                    let name = crate::open_windows::attach_bare(
                        &mut stream,
                        &crate::open_windows::Places::real(),
                        &base,
                        initial_cols,
                        initial_rows,
                        |msg| {
                            let _ = p(UserEvent::Server(msg));
                        },
                    )
                    .await?;
                    (Some(name), true)
                }
                Launch::Named(session) | Launch::Bare(session) => (Some(session), false),
            };
            (Conn::unix(stream), session, attached)
        }
        // One try, and whatever stops it is what the window says: there
        // is nothing on screen yet to keep. No local record (the attach
        // lock, the open-windows list) is read or written for it.
        Transport::Ssh(ssh) => match ssh_hello(ssh).await {
            Ok((conn, daemon)) => {
                tracing::info!(host = %ssh.host.dest, %daemon, "remote plyd answered");
                let (Launch::Named(session) | Launch::Bare(session)) = launch;
                (conn, Some(session), false)
            }
            Err(Refused::Final(why) | Refused::Retry(why)) => {
                tracing::warn!(host = %ssh.host.dest, %why, "remote attach refused");
                let _ = post(UserEvent::Disconnected(why));
                return Ok(());
            }
        },
    };
    let mut target = Reattach {
        session: session.filter(|_| auto_attach),
        cols: initial_cols,
        rows: initial_rows,
    };
    if !attached {
        write_frame(&mut conn.writer, &target.first_msg()).await?;
    }
    let target = std::sync::Arc::new(std::sync::Mutex::new(std::mem::take(&mut target)));

    loop {
        let Conn {
            mut reader,
            mut writer,
            ssh,
        } = conn;
        // Reader task: server -> window. Ends by reporting why.
        let (lost_tx, mut lost_rx) = tokio::sync::oneshot::channel::<String>();
        let post_r = post.clone();
        let target_r = target.clone();
        let read_task = tokio::spawn(async move {
            let why = loop {
                match read_frame::<_, ServerMsg>(&mut reader).await {
                    Ok(msg) => {
                        if let Ok(mut t) = target_r.lock() {
                            t.note_received(&msg);
                        }
                        if !post_r(UserEvent::Server(msg)) {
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
                        if let Some(ssh) = ssh {
                            ssh.end().await;
                        }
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
        // The old ssh is gone before a new one starts.
        drop(writer);
        if let Some(ssh) = ssh {
            ssh.end().await;
        }
        if !post(UserEvent::Reconnecting) {
            return Ok(());
        }
        // The daemon hung up: after a hot-swap that is the old image
        // going, and the same pid is about to answer from the new one.
        // Keystrokes typed meanwhile wait in `commands` and go out after
        // the re-attach, to the same pane ids.
        tracing::info!(%lost, "lost plyd; reconnecting");
        let snapshot = target.lock().map(|t| t.clone()).unwrap_or_default();
        match &transport {
            Transport::Unix(path) => match reconnect_unix(path, &snapshot).await {
                Ok((s, daemon)) => {
                    tracing::info!(session = ?snapshot.session, %daemon, "reconnected to plyd");
                    conn = Conn::unix(s);
                    // A swap onto another build: the window follows it.
                    if !post(UserEvent::DaemonBuild {
                        version: daemon,
                        lost: None,
                    }) {
                        return Ok(());
                    }
                }
                Err(Lost {
                    why,
                    daemon: Some(daemon),
                }) => {
                    let _ = post(UserEvent::DaemonBuild {
                        version: daemon,
                        lost: Some(format!("{lost}; {why}")),
                    });
                    return Ok(());
                }
                Err(Lost { why, daemon: None }) => {
                    let _ = post(UserEvent::Disconnected(format!("{lost}; {why}")));
                    return Ok(());
                }
            },
            // Another machine's daemon is never followed: no build of it
            // is installed here to follow it onto.
            Transport::Ssh(ssh) => {
                let p = post.clone();
                let retrying = move |down: Down<'_>| {
                    let _ = p(match down {
                        Down::Link(why) => UserEvent::RemoteRetry(why.to_string()),
                        Down::Daemon(why) => UserEvent::RemoteWaiting(why.to_string()),
                    });
                };
                match reconnect_ssh(ssh, &snapshot, &retrying).await {
                    Ok((c, daemon)) => {
                        tracing::info!(host = %ssh.host.dest, session = ?snapshot.session, %daemon, "reconnected to the remote plyd");
                        conn = c;
                    }
                    Err(Lost { why, .. }) => {
                        let _ = post(UserEvent::Disconnected(format!("{why}")));
                        return Ok(());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_protocol::PaneId;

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
            let (stream, daemon) = reconnect_unix(&sock, &target).await.unwrap();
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

            let (stream, _) = reconnect_unix(&sock, &target).await.expect("reconnects");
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

    /// The schedule a remote window keeps while its host doesn't answer,
    /// tries taking no time: the waits, in ms.
    fn schedule(give_up: Duration) -> Vec<u64> {
        let (mut now, mut prev, mut out) = (Duration::ZERO, None, Vec::new());
        loop {
            let d = remote_delay(prev, now);
            prev = Some(d);
            now += d;
            out.push(d.as_millis() as u64);
            if now >= give_up {
                return out;
            }
        }
    }

    /// The first minute: 0.5 s doubling to 5 s. Then doubling to a
    /// minute, and never more often than that for the rest of the day.
    #[test]
    fn a_remote_window_backs_off_to_a_minute() {
        let d = schedule(REMOTE_GIVE_UP);
        let mut want = vec![500, 1000, 2000, 4000];
        want.extend([5000; 11]); // to 62.5 s
        want.extend([10_000, 20_000, 40_000]);
        assert_eq!(&d[..want.len()], want);
        assert!(d[want.len()..].iter().all(|&ms| ms == 60_000), "{d:?}");
        // A day of a host that is off: about 1,440 ssh runs, not 17,000.
        assert!(d.len() < 1_500, "{} tries in a day", d.len());
    }

    /// Time for a reconnect test: it moves only when slept on, at once,
    /// and remembers each wait.
    #[derive(Default)]
    struct FakeClock {
        now: Arc<std::sync::Mutex<Duration>>,
        slept: Arc<std::sync::Mutex<Vec<Duration>>>,
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            *self.now.lock().unwrap()
        }
        /// Time passes when the sleep is first polled: a sleep that loses
        /// a race unpolled never happened.
        fn sleep(
            &self,
            d: Duration,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
            let (now, slept) = (self.now.clone(), self.slept.clone());
            Box::pin(async move {
                *now.lock().unwrap() += d;
                slept.lock().unwrap().push(d);
                tokio::task::yield_now().await;
            })
        }
    }

    impl FakeClock {
        fn slept_ms(&self) -> Vec<u64> {
            let s = self.slept.lock().unwrap();
            s.iter().map(|d| d.as_millis() as u64).collect()
        }
    }

    fn fake_pace(clock: &Arc<FakeClock>, give_up: Duration) -> Pace {
        Pace {
            clock: clock.clone(),
            give_up,
            poke: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// A short scratch dir of its own, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = PathBuf::from(format!("/tmp/p{:x}g{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn count(&self) -> usize {
            std::fs::read_to_string(self.0.join("count"))
                .map(|s| s.lines().count())
                .unwrap_or(0)
        }

        fn ssh_pid(&self) -> i32 {
            std::fs::read_to_string(self.0.join("ssh.pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The stand-in `ssh` of [`crate::scratch::fake_ssh`], in `at`.
    fn fake_ssh(at: &Scratch, remote: &std::path::Path) -> Ssh {
        crate::scratch::fake_ssh(&at.0, remote)
    }

    /// The window's side of `drive`: what it was told, and its keys.
    fn window() -> (
        impl Fn(UserEvent) -> bool + Clone + Send + Sync + 'static,
        tokio::sync::mpsc::UnboundedReceiver<UserEvent>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (move |e| tx.send(e).is_ok(), rx)
    }

    /// A process that is gone and reaped: not even a zombie answers.
    fn reaped(pid: i32) -> bool {
        let alive = unsafe { libc::kill(pid, 0) };
        alive != 0
    }

    /// A remote host with no plyd: the window is told so, in the bridge's
    /// words, after one ssh — no second `Hello`, and no daemon started,
    /// there or here. Starting one on another machine from here would
    /// start it without that machine's keychain session. A first attach
    /// fails at once: only a window that was attached waits for a plyd
    /// (`a_restarting_remote_daemon_is_waited_for`).
    #[tokio::test]
    async fn remote_window_never_spawns_plyd() {
        let at = Scratch::new("n");
        let remote = at.0.join("remote");
        std::fs::create_dir_all(&remote).unwrap();
        let ssh = fake_ssh(&at, &remote);
        let want_argv = crate::remote::ssh_args(&ssh.host);
        let (post, mut told) = window();
        let (_keys, commands) = tokio::sync::mpsc::unbounded_channel();
        let ran = tokio::time::timeout(
            Duration::from_secs(30),
            drive(
                post,
                commands,
                80,
                24,
                Launch::Named("main".into()),
                true,
                Transport::Ssh(ssh),
            ),
        )
        .await
        .expect("timed out");
        assert!(ran.is_ok(), "{ran:?}");
        let mut said = Vec::new();
        while let Ok(e) = told.try_recv() {
            match e {
                UserEvent::Disconnected(why) => said.push(why),
                UserEvent::Server(m) => panic!("a frame from nowhere: {m:?}"),
                _ => {}
            }
        }
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("no plyd running on ")
                && said[0].ends_with("(open ply there once to start it)"),
            "{said:?}"
        );
        assert_eq!(at.count(), 1, "the refusal was asked again");
        let argv = std::fs::read_to_string(at.0.join("argv")).unwrap();
        assert_eq!(argv.lines().collect::<Vec<_>>(), want_argv);
        assert!(
            !remote.join("ply/sock").exists(),
            "a plyd was started there"
        );
        assert!(reaped(at.ssh_pid()), "ssh left behind");
    }

    /// The link drops (the ssh behind the window killed): the window says
    /// it is reconnecting, runs ssh again — one at a time, the old one
    /// reaped — and is back on the same session and the same pane, whose
    /// shell answers.
    #[tokio::test]
    async fn reconnect_after_transport_drop() {
        let d = crate::scratch::Daemon::start("rc").await;
        let at = Scratch::new("f");
        let ssh = fake_ssh(&at, &d.dir);
        let (post, mut told) = window();
        let (keys, commands) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(drive(
            post,
            commands,
            80,
            24,
            Launch::Named("rc".into()),
            true,
            Transport::Ssh(ssh),
        ));
        let run = async {
            async fn attached(
                told: &mut tokio::sync::mpsc::UnboundedReceiver<UserEvent>,
            ) -> PaneId {
                loop {
                    match told.recv().await {
                        Some(UserEvent::Server(ServerMsg::Attached { session, layout })) => {
                            assert_eq!(session, "rc");
                            return layout.focused;
                        }
                        Some(UserEvent::Disconnected(why)) => panic!("gave up: {why}"),
                        None => panic!("drive ended"),
                        _ => {}
                    }
                }
            }
            async fn shows(
                told: &mut tokio::sync::mpsc::UnboundedReceiver<UserEvent>,
                pane: PaneId,
                needle: &str,
            ) {
                let mut seen = Vec::new();
                loop {
                    match told.recv().await {
                        Some(UserEvent::Server(
                            ServerMsg::PaneOutput { pane: p, bytes }
                            | ServerMsg::PaneReplay { pane: p, bytes },
                        )) if p == pane => {
                            seen.extend_from_slice(&bytes);
                            if seen.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                                return;
                            }
                        }
                        Some(UserEvent::Disconnected(why)) => panic!("gave up: {why}"),
                        None => panic!("drive ended"),
                        _ => {}
                    }
                }
            }
            let pane = attached(&mut told).await;
            keys.send(ClientMsg::SendInput {
                pane,
                bytes: b"printf 'PLY%s\\n' ONE\n".to_vec(),
            })
            .unwrap();
            shows(&mut told, pane, "PLYONE").await;

            let first = at.ssh_pid();
            assert_eq!(unsafe { libc::kill(first, libc::SIGKILL) }, 0);
            loop {
                match told.recv().await {
                    Some(UserEvent::Reconnecting) => break,
                    Some(UserEvent::Disconnected(why)) => panic!("gave up: {why}"),
                    None => panic!("drive ended"),
                    _ => {}
                }
            }
            let again = attached(&mut told).await;
            assert_eq!(again, pane, "another pane after the reconnect");
            assert!(reaped(first), "the dropped ssh was not reaped");
            keys.send(ClientMsg::SendInput {
                pane,
                bytes: b"printf 'PLY%s\\n' TWO\n".to_vec(),
            })
            .unwrap();
            shows(&mut told, pane, "PLYTWO").await;
            assert_eq!(at.count(), 2, "one ssh per connection");
            let second = at.ssh_pid();
            assert_ne!(second, first);
            // The window closes: drive ends and takes its ssh with it.
            drop(keys);
            task.await.unwrap().unwrap();
            assert!(reaped(second), "ssh left behind the closed window");
        };
        let mut d = d;
        tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert!(d.alive(), "{}", d.log());
    }

    /// The link drops, and the host now refuses this machine (a key
    /// revoked): one more ssh, one failed login there, and none after —
    /// not one every few seconds for a day, which is a lockout of this
    /// machine by the other's fail2ban. The window says what to fix.
    #[tokio::test]
    async fn auth_failure_after_a_drop_stops_trying() {
        let d = crate::scratch::Daemon::start("af").await;
        let at = Scratch::new("a");
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &d.dir);
        // Under an hour of fake time: a loop that kept trying would end
        // in seconds, with the count to show it.
        ssh.pace = fake_pace(&clock, Duration::from_secs(3600));
        let (post, mut told) = window();
        let (_keys, commands) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(drive(
            post,
            commands,
            80,
            24,
            Launch::Named("af".into()),
            true,
            Transport::Ssh(ssh),
        ));
        let run = async {
            loop {
                match told.recv().await {
                    Some(UserEvent::Server(ServerMsg::Attached { .. })) => break,
                    Some(UserEvent::Disconnected(why)) => panic!("gave up: {why}"),
                    None => panic!("drive ended"),
                    _ => {}
                }
            }
            std::fs::write(
                at.0.join("says"),
                "me@box: Permission denied (publickey).\n",
            )
            .unwrap();
            assert_eq!(unsafe { libc::kill(at.ssh_pid(), libc::SIGKILL) }, 0);
            let mut retried = 0;
            let why = loop {
                match told.recv().await {
                    Some(UserEvent::Disconnected(why)) => break why,
                    Some(UserEvent::RemoteRetry(_)) => retried += 1,
                    None => panic!("drive ended without a word"),
                    _ => {}
                }
            };
            // drive is over: nothing is left to run ssh again.
            task.await.unwrap().unwrap();
            (why, retried)
        };
        let mut d = d;
        let (why, retried) = tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert_eq!(
            at.count(),
            2,
            "ssh ran again after the host refused this machine"
        );
        assert_eq!(retried, 0, "a refusal was taken for the network");
        assert_eq!(clock.slept_ms(), [500], "waited past the refusal");
        assert_eq!(
            why,
            "ssh refused this machine (me@box: Permission denied (publickey).); fix access, then close this window and attach again"
        );
        assert!(d.alive(), "{}", d.log());
    }

    /// A host that doesn't answer (the network) is tried again on the
    /// slowing schedule — every few seconds for a minute, then at most
    /// once a minute — one ssh per try, until the window gives up.
    #[tokio::test]
    async fn network_failure_slows_to_once_a_minute() {
        let at = Scratch::new("w");
        std::fs::write(
            at.0.join("says"),
            "ssh: connect to host box port 22: Connection refused\n",
        )
        .unwrap();
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &at.0);
        let give_up = Duration::from_secs(15 * 60);
        ssh.pace = fake_pace(&clock, give_up);
        let target = Reattach {
            session: Some("main".into()),
            cols: 80,
            rows: 24,
        };
        let said = Mutex::new(Vec::new());
        let retrying = |down: Down<'_>| match down {
            Down::Link(why) => said.lock().unwrap().push(why.to_string()),
            Down::Daemon(why) => panic!("no plyd? {why}"),
        };
        let lost = tokio::time::timeout(
            Duration::from_secs(60),
            reconnect_ssh(&ssh, &target, &retrying),
        )
        .await
        .expect("timed out");
        let Err(Lost { why, .. }) = lost else {
            panic!("connected to nothing")
        };
        assert_eq!(
            why.to_string(),
            "no answer for 15 minutes (ssh me@box: ssh: connect to host box port 22: Connection refused); close this window and attach again"
        );
        let slept = clock.slept_ms();
        assert_eq!(slept, schedule(give_up), "not the schedule");
        assert_eq!(at.count(), slept.len(), "one ssh per wait");
        assert_eq!(said.lock().unwrap().len(), slept.len());
        // After the first minute, a minute apart.
        let mut t = 0;
        let late: Vec<u64> = slept
            .iter()
            .filter(|&&ms| {
                t += ms;
                t > 62_500
            })
            .copied()
            .collect();
        assert_eq!(&late[..3], [10_000, 20_000, 40_000]);
        assert!(late[3..].iter().all(|&ms| ms == 60_000), "{late:?}");
        assert!(slept.len() < 40, "{} tries in 15 minutes", slept.len());
        assert!(reaped(at.ssh_pid()), "ssh left behind");
    }

    /// A key in the window while it is down tries at once — but never
    /// more than once a second, however fast the keys come.
    #[tokio::test]
    async fn a_key_tries_now_but_at_most_once_a_second() {
        let at = Scratch::new("k");
        std::fs::write(
            at.0.join("says"),
            "ssh: connect to host box port 22: Operation timed out\n",
        )
        .unwrap();
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &at.0);
        ssh.pace = fake_pace(&clock, Duration::from_secs(60));
        let poke = ssh.poke();
        let target = Reattach::default();
        // A key held down: a poke before every wait.
        let retrying = |_: Down<'_>| poke.notify_one();
        poke.notify_one();
        let ended = tokio::time::timeout(
            Duration::from_secs(20),
            reconnect_ssh(&ssh, &target, &retrying),
        )
        .await;
        assert!(
            ended.is_ok(),
            "a held key ran ssh without pause: {} runs",
            at.count()
        );
        let slept = clock.slept_ms();
        // The first poke had no try before it: straight in. Every later
        // one waits out the rest of the second since the last try.
        assert!(slept.iter().all(|&ms| ms == 1000), "{slept:?}");
        assert_eq!(at.count(), slept.len() + 1);
    }

    /// The remote plyd restarting (`restart now` there): the host answers
    /// "no plyd running" for 30 s, then serves again. A window that was
    /// attached waits for it, trying at the first minute's pace, and is
    /// back on its session — not stopped at the first "no plyd".
    #[tokio::test]
    async fn a_restarting_remote_daemon_is_waited_for() {
        let d = crate::scratch::Daemon::start("dw").await;
        let at = Scratch::new("d");
        std::fs::write(at.0.join("away"), "").unwrap();
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &d.dir);
        ssh.pace = fake_pace(&clock, REMOTE_GIVE_UP);
        let target = Reattach {
            session: Some("dw".into()),
            cols: 80,
            rows: 24,
        };
        let waited = Mutex::new(Vec::new());
        let retrying = |down: Down<'_>| match down {
            Down::Daemon(why) => {
                waited.lock().unwrap().push(why.to_string());
                // Back after 30 s.
                if clock.now() >= Duration::from_secs(30) {
                    let _ = std::fs::remove_file(at.0.join("away"));
                }
            }
            Down::Link(why) => panic!("taken for the network: {why}"),
        };
        let mut d = d;
        let run = async {
            let (mut conn, daemon) = reconnect_ssh(&ssh, &target, &retrying)
                .await
                .unwrap_or_else(|l| panic!("stopped waiting: {}", l.why));
            let session = loop {
                if let ServerMsg::Attached { session, .. } =
                    read_frame(&mut conn.reader).await.unwrap()
                {
                    break session;
                }
            };
            conn.close().await;
            (daemon, session)
        };
        let (daemon, session) = tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert_eq!(daemon, env!("CARGO_PKG_VERSION"));
        assert_eq!(session, "dw");
        let waited = waited.into_inner().unwrap();
        assert!(!waited.is_empty());
        assert!(
            waited.iter().all(|w| w.starts_with("no plyd running on ")),
            "{waited:?}"
        );
        // 0.5 s doubling to 5 s: the try after 30 s sees it gone, the
        // next one is in.
        let slept = clock.slept_ms();
        assert_eq!(
            slept,
            [500, 1000, 2000, 4000, 5000, 5000, 5000, 5000, 5000, 5000]
        );
        assert_eq!(at.count(), slept.len(), "one ssh per wait");
        assert_eq!(waited.len(), slept.len() - 1);
        assert!(reaped(at.ssh_pid()), "ssh left behind");
        assert!(d.alive(), "{}", d.log());
    }

    /// A remote plyd that doesn't come back: the window waits two
    /// minutes from the first "no plyd", then stops and says so — a host
    /// nobody is starting a plyd on is not asked every 5 s for a day.
    #[tokio::test]
    async fn a_remote_daemon_that_never_comes_back_is_waited_for_two_minutes() {
        let at = Scratch::new("v");
        std::fs::write(at.0.join("away"), "").unwrap();
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &at.0.join("none"));
        ssh.pace = fake_pace(&clock, REMOTE_GIVE_UP);
        let target = Reattach::default();
        let waits = std::sync::atomic::AtomicUsize::new(0);
        let retrying = |down: Down<'_>| match down {
            Down::Daemon(_) => {
                waits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Down::Link(why) => panic!("taken for the network: {why}"),
        };
        let lost = tokio::time::timeout(
            Duration::from_secs(60),
            reconnect_ssh(&ssh, &target, &retrying),
        )
        .await
        .expect("timed out");
        let Err(Lost { why, .. }) = lost else {
            panic!("attached to nothing")
        };
        let why = why.to_string();
        assert!(why.starts_with("no plyd running on "), "{why}");
        assert!(
            why.ends_with(
                "(open ply there once to start it); waited 2 minutes for it to start again; close this window and attach again"
            ),
            "{why}"
        );
        let slept = clock.slept_ms();
        let total: u64 = slept.iter().sum();
        // From the first "no plyd" (at 0.5 s) to the first try two
        // minutes after it, every 5 s at most.
        assert!(
            (120_500..=125_500).contains(&total),
            "{total} ms: {slept:?}"
        );
        assert!(slept.iter().all(|&ms| ms <= 5000), "{slept:?}");
        assert_eq!(at.count(), slept.len(), "one ssh per wait");
        assert_eq!(
            waits.load(std::sync::atomic::Ordering::Relaxed),
            slept.len() - 1
        );
        assert!(reaped(at.ssh_pid()), "ssh left behind");
    }

    /// A host that said "no plyd" once and then stopped answering (its
    /// network went too): the fast pace is for the two minutes of
    /// waiting for a plyd only; after that it is the network's schedule
    /// again, slowing to once a minute — not an ssh every 5 s for a day.
    #[tokio::test]
    async fn waiting_for_a_daemon_does_not_keep_the_network_fast() {
        let at = Scratch::new("x");
        std::fs::write(at.0.join("away"), "").unwrap();
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &at.0.join("none"));
        let give_up = Duration::from_secs(15 * 60);
        ssh.pace = fake_pace(&clock, give_up);
        let retrying = |down: Down<'_>| {
            if let Down::Daemon(_) = down {
                // From now on the host doesn't answer at all.
                std::fs::write(
                    at.0.join("says"),
                    "ssh: connect to host box port 22: Operation timed out\n",
                )
                .unwrap();
            }
        };
        let lost = tokio::time::timeout(
            Duration::from_secs(60),
            reconnect_ssh(&ssh, &Reattach::default(), &retrying),
        )
        .await
        .expect("timed out");
        let Err(Lost { why, .. }) = lost else {
            panic!("attached to nothing")
        };
        assert!(
            why.to_string().starts_with("no answer for 15 minutes"),
            "{why}"
        );
        let slept = clock.slept_ms();
        let mut t = 0;
        let mut late = Vec::new();
        for &ms in &slept {
            if t <= 120_500 {
                assert!(ms <= 5000, "slow while waiting for plyd: {slept:?}");
            } else {
                late.push(ms);
            }
            t += ms;
        }
        assert!(late.contains(&60_000), "never slowed: {slept:?}");
        assert!(slept.len() < 60, "{} tries in 15 minutes", slept.len());
    }

    /// The same through the window's own loop: an attached remote window
    /// whose plyd goes away is told it is waiting (never that the link is
    /// down, and never that it gave up), and comes back to the same pane
    /// when plyd answers again.
    #[tokio::test]
    async fn a_remote_window_says_it_waits_for_its_daemon() {
        let d = crate::scratch::Daemon::start("dv").await;
        let at = Scratch::new("e");
        let clock = Arc::new(FakeClock::default());
        let mut ssh = fake_ssh(&at, &d.dir);
        ssh.pace = fake_pace(&clock, REMOTE_GIVE_UP);
        let (post, mut told) = window();
        let (_keys, commands) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(drive(
            post,
            commands,
            80,
            24,
            Launch::Named("dv".into()),
            true,
            Transport::Ssh(ssh),
        ));
        let run = async {
            let attached = |e: Option<UserEvent>| match e {
                Some(UserEvent::Server(ServerMsg::Attached { layout, .. })) => Some(layout.focused),
                Some(UserEvent::Disconnected(why)) => panic!("gave up: {why}"),
                Some(UserEvent::RemoteRetry(why)) => panic!("taken for the network: {why}"),
                None => panic!("drive ended"),
                _ => None,
            };
            let pane = loop {
                if let Some(p) = attached(told.recv().await) {
                    break p;
                }
            };
            std::fs::write(at.0.join("away"), "").unwrap();
            assert_eq!(unsafe { libc::kill(at.ssh_pid(), libc::SIGKILL) }, 0);
            let mut waiting = 0;
            let again = loop {
                let e = told.recv().await;
                if let Some(UserEvent::RemoteWaiting(why)) = &e {
                    assert!(why.starts_with("no plyd running on "), "{why}");
                    waiting += 1;
                    if waiting == 3 {
                        std::fs::remove_file(at.0.join("away")).unwrap();
                    }
                    continue;
                }
                if let Some(p) = attached(e) {
                    break p;
                }
            };
            assert_eq!(again, pane, "another pane after the wait");
            assert!(waiting >= 3, "{waiting}");
            task.abort();
        };
        let mut d = d;
        tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
        assert!(d.alive(), "{}", d.log());
    }

    /// ⌘o's listing of a `[remote] hosts` entry: one ssh through the
    /// bridge, its sessions back, ssh reaped. Asked by a ply of another
    /// release, the remote plyd keeps its pid and goes on serving: the
    /// bridge, not plyd, meets the version, so no listing ever makes it
    /// restart, step aside or exit.
    #[tokio::test]
    async fn a_hosts_sessions_are_listed_and_its_plyd_stays() {
        let mut d = crate::scratch::Daemon::start("ls").await;
        let mut c = d.client().await;
        c.send(&ClientMsg::Attach {
            session: "work".into(),
            cols: 80,
            rows: 24,
        })
        .await;
        c.attached().await;
        let pid = d.pid();
        let at = Scratch::new("l1");
        let ssh = fake_ssh(&at, &d.dir);
        for version in ["0.0.1", env!("CARGO_PKG_VERSION"), "999.0.0"] {
            let listing = list_within_as(&ssh, Duration::from_secs(15), version).await;
            let Listing::Sessions(list) = listing else {
                panic!("{version}: {listing:?}; log:\n{}", d.log());
            };
            assert_eq!(
                list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
                ["work"]
            );
            assert!(reaped(at.ssh_pid()), "ssh left behind after {version}");
            assert!(d.alive(), "plyd went after {version}: {}", d.log());
            assert_eq!(d.pid(), pid);
        }
        assert_eq!(at.count(), 3, "one ssh per listing");
        // Still serving the window that was on it.
        c.send(&ClientMsg::ListSessions).await;
        loop {
            if let ServerMsg::Sessions(l) = c.next().await {
                assert_eq!(l.len(), 1);
                break;
            }
        }
    }

    /// A host that never answers: the picker is up at once (the ask is
    /// on its own thread), the ask is given up at its 2 s bound with
    /// nothing to show, ssh is killed and reaped (not even a zombie
    /// left), and the thread has ended.
    #[test]
    fn a_host_that_never_answers_is_given_up_at_the_bound() {
        use std::os::unix::fs::PermissionsExt;
        let at = Scratch::new("l2");
        let script = at.0.join("ssh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}/ssh.pid'\nexec sleep 30\n",
                at.0.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut ssh = Ssh::new(Host {
            label: "slow".into(),
            dest: "slow".into(),
            ply: "ply".into(),
        });
        ssh.program = script.into_os_string();
        let start = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = spawn_list(ssh, REMOTE_LIST_WITHIN, move |l| {
            let _ = tx.send(l);
        })
        .unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(300),
            "the picker waited on the host: {:?}",
            start.elapsed()
        );
        let listing = rx.recv_timeout(Duration::from_secs(10)).expect("no word");
        let took = start.elapsed();
        assert!(matches!(listing, Listing::Silent), "{listing:?}");
        assert!(
            took >= REMOTE_LIST_WITHIN && took < REMOTE_LIST_WITHIN + Duration::from_secs(3),
            "{took:?}"
        );
        thread.join().unwrap();
        assert!(
            start.elapsed() < REMOTE_LIST_WITHIN + Duration::from_secs(3),
            "the thread outlived its bound: {:?}",
            start.elapsed()
        );
        assert!(reaped(at.ssh_pid()), "ssh left behind");
    }

    /// A host that says no within the bound: its reason, at once, for the
    /// picker's one dim row; ssh reaped.
    #[tokio::test]
    async fn a_host_that_refuses_says_why() {
        let at = Scratch::new("l3");
        std::fs::write(
            at.0.join("says"),
            "me@box: Permission denied (publickey).\n",
        )
        .unwrap();
        let ssh = fake_ssh(&at, &at.0);
        let start = std::time::Instant::now();
        let listing = list_within(&ssh, REMOTE_LIST_WITHIN).await;
        let Listing::Unreachable(why) = listing else {
            panic!("{listing:?}");
        };
        assert!(why.contains("Permission denied (publickey)"), "{why}");
        assert!(
            start.elapsed() < REMOTE_LIST_WITHIN,
            "{:?}",
            start.elapsed()
        );
        assert!(reaped(at.ssh_pid()), "ssh left behind");
        assert_eq!(at.count(), 1);
    }
}
