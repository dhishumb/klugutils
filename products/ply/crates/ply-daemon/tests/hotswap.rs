// A daemon upgrade must not end a shell. plyd execs the new binary over
// itself — same pid, PTY masters and listening socket carried across with
// FD_CLOEXEC cleared, each pane's screen in a handoff manifest — and the
// new image adopts every pane under its old id. These tests drive real
// daemons through each trigger (SIGUSR1, `UpgradeDaemon`, a mismatched
// `Hello`) and check the shells on the other side are the same processes.
//
// Every daemon here lives under its own /tmp/p{pid}h* dir and is signalled
// by its exact pid; `Daemon`'s drop kills it so a failed test can't leak one.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ply_protocol::{
    ClientMsg, Hello, LayoutSnapshot, PROTOCOL_VERSION, PaneId, ServerMsg, SplitDir, StoreOp,
    StoreReply, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

const SESSION: &str = "hs";

fn bin_path() -> PathBuf {
    // Cargo's own path to the binary: test executables moved out of
    // target/debug/deps in cargo 1.100, so "beside the test" broke.
    env!("CARGO_BIN_EXE_plyd").into()
}

struct Daemon {
    child: Child,
    dir: PathBuf,
}

impl Daemon {
    /// `exec_path`, when given, is what the daemon treats as its own
    /// binary (`PLYD_EXEC_PATH`): starts as a copy of plyd, and the test
    /// replaces it to "install" an upgrade.
    async fn spawn(tag: &str, exec_path: Option<&Path>) -> Self {
        let dir = PathBuf::from(format!("/tmp/p{:x}h{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self::spawn_in(dir, exec_path).await
    }

    async fn spawn_in(dir: PathBuf, exec_path: Option<&Path>) -> Self {
        // tracing writes to stdout; keep it for the failure messages.
        let log = std::fs::File::create(dir.join("plyd.log")).unwrap();
        let mut cmd = Command::new(bin_path());
        cmd.env("XDG_RUNTIME_DIR", &dir)
            .env("PLY_STATE_DIR", &dir)
            .env("PLY_NO_RC", "1")
            .env("SHELL", "/bin/sh")
            // Its own config (absent unless a test writes it): never the
            // user's, nor a shared one under /tmp.
            .env("PLY_CONFIG", dir.join("config.toml"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("HOME")
            .env_remove("PLYD_EXEC_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log));
        if let Some(p) = exec_path {
            cmd.env("PLYD_EXEC_PATH", p);
        }
        let child = cmd.spawn().expect("spawn plyd");
        let d = Daemon { child, dir };
        let sock = d.sock();
        for _ in 0..200 {
            if sock.exists() && UnixStream::connect(&sock).await.is_ok() {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("socket never came up at {sock:?}");
    }

    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    fn sock(&self) -> PathBuf {
        self.dir.join("ply/sock")
    }

    fn manifest(&self) -> PathBuf {
        self.dir.join("ply/handoff")
    }

    fn status(&self) -> PathBuf {
        self.dir.join("ply/swap-status")
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn signal(&self, sig: i32) {
        // Exactly this daemon's pid, never by name.
        assert_eq!(unsafe { libc::kill(self.pid(), sig) }, 0);
    }

    /// Wait for the swap-status line a swap leaves behind.
    async fn wait_status(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(s) = std::fs::read_to_string(self.status())
                && s.ends_with('\n')
            {
                return s.trim().to_string();
            }
            assert!(
                Instant::now() < deadline,
                "no swap status; log:\n{}",
                self.log()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn clear_status(&self) {
        let _ = std::fs::remove_file(self.status());
    }

    /// The daemon's argv as `ps` reports it: after a swap it is the new
    /// image's, which proves an exec happened under the same pid.
    fn argv(&self) -> String {
        let out = Command::new("/bin/ps")
            .args(["-o", "command=", "-p", &self.pid().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("plyd.log")).unwrap_or_default()
    }

    /// Install `script` as the daemon's exec path, the way an installer
    /// replaces a binary: written beside it and renamed over it.
    fn install(&self, exec_path: &Path, script: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let tmp = exec_path.with_extension("new");
        std::fs::write(&tmp, script).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).unwrap();
        std::fs::rename(&tmp, exec_path).unwrap();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A wrapper standing in for a newly installed plyd: same code, different
/// bytes on disk. `pre` runs first, in the process being exec'd.
fn wrapper(pre: &str) -> String {
    format!("#!/bin/sh\n{pre}\nexec '{}' \"$@\"\n", bin_path().display())
}

struct Client {
    r: OwnedReadHalf,
    w: OwnedWriteHalf,
    /// Everything a pane has shown this connection: replays and output.
    seen: std::collections::HashMap<PaneId, Vec<u8>>,
    layout: Option<LayoutSnapshot>,
    exits: Vec<PaneId>,
}

impl Client {
    async fn hello_as(sock: &Path, version: &str) -> (Self, ServerMsg) {
        let stream = UnixStream::connect(sock).await.expect("connect");
        let (r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: version.into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await
        .unwrap();
        let mut c = Client {
            r,
            w,
            seen: Default::default(),
            layout: None,
            exits: Vec::new(),
        };
        let reply = timeout(
            Duration::from_secs(10),
            read_frame::<_, ServerMsg>(&mut c.r),
        )
        .await
        .expect("hello timed out")
        .expect("hello reply");
        (c, reply)
    }

    async fn connect(sock: &Path) -> Self {
        let (c, reply) = Self::hello_as(sock, env!("CARGO_PKG_VERSION")).await;
        assert!(matches!(reply, ServerMsg::Hello(_)), "got {reply:?}");
        c
    }

    /// Connect until the *new* image answers: a connect that lands in
    /// the backlog during the exec is accepted by whichever image gets to
    /// it, and the old one may hang up on it.
    async fn reconnect(sock: &Path) -> Self {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(stream) = UnixStream::connect(sock).await {
                let (r, mut w) = stream.into_split();
                let hello = ClientMsg::Hello(Hello {
                    version: env!("CARGO_PKG_VERSION").into(),
                    protocol_version: PROTOCOL_VERSION,
                });
                if write_frame(&mut w, &hello).await.is_ok() {
                    let mut c = Client {
                        r,
                        w,
                        seen: Default::default(),
                        layout: None,
                        exits: Vec::new(),
                    };
                    if let Ok(Ok(ServerMsg::Hello(_))) =
                        timeout(Duration::from_secs(5), read_frame(&mut c.r)).await
                    {
                        return c;
                    }
                }
            }
            assert!(Instant::now() < deadline, "never reconnected");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn send(&mut self, msg: &ClientMsg) {
        write_frame(&mut self.w, msg).await.unwrap();
    }

    async fn next(&mut self) -> Option<ServerMsg> {
        match timeout(
            Duration::from_secs(10),
            read_frame::<_, ServerMsg>(&mut self.r),
        )
        .await
        {
            Ok(Ok(m)) => {
                match &m {
                    ServerMsg::PaneOutput { pane, bytes }
                    | ServerMsg::PaneReplay { pane, bytes } => {
                        self.seen.entry(*pane).or_default().extend_from_slice(bytes)
                    }
                    ServerMsg::Attached { layout, .. } | ServerMsg::Layout(layout) => {
                        self.layout = Some(layout.clone())
                    }
                    ServerMsg::PaneExit { pane, .. } => self.exits.push(*pane),
                    _ => {}
                }
                Some(m)
            }
            Ok(Err(_)) => None,
            Err(_) => panic!("timed out waiting for a frame"),
        }
    }

    /// Attach and return the focused pane and the replays that came with
    /// the attach, keyed by pane.
    async fn attach(&mut self) -> (PaneId, std::collections::HashMap<PaneId, Vec<u8>>) {
        self.send(&ClientMsg::Attach {
            session: SESSION.into(),
            cols: 80,
            rows: 24,
        })
        .await;
        let focused = loop {
            if let ServerMsg::Attached { layout, .. } = self.next().await.expect("attached") {
                break layout.focused;
            }
        };
        // Every pane's replay follows; the focused one is all the tests
        // need, and the rest land in `seen` as they arrive.
        let mut replays = std::collections::HashMap::new();
        while !replays.contains_key(&focused) {
            if let ServerMsg::PaneReplay { pane, bytes } = self.next().await.expect("replay") {
                replays.insert(pane, bytes);
            }
        }
        (focused, replays)
    }

    async fn type_in(&mut self, pane: PaneId, line: &str) {
        self.send(&ClientMsg::SendInput {
            pane,
            bytes: format!("{line}\n").into_bytes(),
        })
        .await;
    }

    async fn wait_for(&mut self, pane: PaneId, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !contains(self.seen.get(&pane).map_or(&[][..], |v| v), needle) {
            assert!(
                Instant::now() < deadline,
                "{needle} never appeared in {pane}"
            );
            self.next().await.expect("connection closed");
        }
    }

    /// The shell's pid, from `$$`, so a test can tell the *same* shell
    /// from a respawned one.
    async fn shell_pid(&mut self, pane: PaneId) -> i32 {
        self.type_in(pane, "printf 'PLYPID%s\\n' $$").await;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(pid) = self.seen.get(&pane).and_then(|v| marker_pid(v)) {
                return pid;
            }
            assert!(Instant::now() < deadline, "no pid from {pane}");
            self.next().await.expect("connection closed");
        }
    }

    /// `UpgradeDaemon` that the daemon accepts and then fails to carry
    /// out; returns the error.
    async fn upgrade_refused(&mut self) -> String {
        self.send(&ClientMsg::UpgradeDaemon).await;
        match self.next_reply().await {
            Some(ServerMsg::Ack) => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        match self.next_reply().await {
            Some(ServerMsg::Error(e)) => e,
            other => panic!("expected Error, got {other:?}"),
        }
    }

    /// The next frame that isn't news the daemon pushes unasked (pane
    /// marks, desktop notices).
    async fn next_reply(&mut self) -> Option<ServerMsg> {
        loop {
            match self.next().await {
                Some(ServerMsg::Marks(_) | ServerMsg::Notice(_)) => {}
                other => return other,
            }
        }
    }

    /// Read until the daemon hangs up.
    async fn until_eof(&mut self) {
        while self.next().await.is_some() {}
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// The last `PLYPID<digits>` in a pane's output. The typed line is
/// `printf 'PLYPID%s\n' $$`, which never has digits after the marker.
fn marker_pid(hay: &[u8]) -> Option<i32> {
    let s = String::from_utf8_lossy(hay);
    let hits: Vec<usize> = s.match_indices("PLYPID").map(|(i, _)| i).collect();
    hits.into_iter().rev().find_map(|i| {
        let digits: String = s[i + 6..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse().ok()
    })
}

fn all_panes(l: &LayoutSnapshot) -> Vec<PaneId> {
    let mut v = Vec::new();
    for w in &l.windows {
        v.extend(ply_mux::leaves(&ply_mux::from_wire(&w.tree)));
        v.extend(w.floating.iter().map(|f| f.pane));
    }
    v
}

/// What every swap must leave behind: the same pid running new code, no
/// manifest, a socket that answers, and the pane under its old id with
/// the same shell in it and its history on screen.
async fn assert_survived(d: &mut Daemon, pane: PaneId, shell: i32, before: &str) -> Client {
    assert!(d.alive(), "daemon died; log:\n{}", d.log());
    assert!(
        d.argv().contains("--adopt"),
        "same pid but no exec happened: {}",
        d.argv()
    );
    assert!(!d.manifest().exists(), "manifest left behind");
    let mut c = Client::reconnect(&d.sock()).await;
    let (focused, replays) = c.attach().await;
    assert_eq!(focused, pane, "pane id changed across the swap");
    assert!(
        contains(&replays[&pane], before),
        "history did not cross the swap"
    );
    assert_eq!(c.shell_pid(pane).await, shell, "a different shell answered");
    c.type_in(pane, "printf 'PLY%s\\n' AFTER").await;
    c.wait_for(pane, "PLYAFTER").await;
    c
}

async fn shell_with_history(c: &mut Client) -> (PaneId, i32) {
    let (pane, _) = c.attach().await;
    c.type_in(pane, "printf 'PLY%s\\n' BEFORE").await;
    c.wait_for(pane, "PLYBEFORE").await;
    let pid = c.shell_pid(pane).await;
    (pane, pid)
}

#[tokio::test]
async fn sigusr1_swap_keeps_the_shell() {
    let mut d = Daemon::spawn("a", None).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;

        d.signal(libc::SIGUSR1);
        // The old image's connection dies with it.
        c.until_eof().await;
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        assert_survived(&mut d, pane, shell, "PLYBEFORE").await;

        // And again: the new image hands over as well as the first did.
        d.clear_status();
        d.signal(libc::SIGUSR1);
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        assert_survived(&mut d, pane, shell, "PLYAFTER").await;
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

async fn store_status(c: &mut Client) -> ply_protocol::StoreStatus {
    c.send(&ClientMsg::Store(StoreOp::Status)).await;
    loop {
        match c.next().await {
            Some(ServerMsg::Store(StoreReply::Status(st))) => return st,
            Some(_) => {}
            None => panic!("hung up"),
        }
    }
}

/// The state stays open across a swap even when the keychain won't give
/// the new image the key (a rebuild is a new binary to it): the old image
/// hands the key over in a pipe, named by `--key-fd`.
#[tokio::test]
async fn a_swap_hands_the_state_key_over() {
    let mut d = Daemon::spawn("k", None).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;
        assert_eq!(store_status(&mut c).await.state, "open");
        // The keystore loses the key: only the handoff can open it now.
        let keys = d.dir.join(".test-keystore");
        for e in std::fs::read_dir(&keys).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        d.signal(libc::SIGUSR1);
        c.until_eof().await;
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        assert!(d.argv().contains("--key-fd"), "{}", d.argv());
        let mut c = assert_survived(&mut d, pane, shell, "PLYBEFORE").await;
        let st = store_status(&mut c).await;
        assert_eq!(st.state, "open", "{st:?}\n{}", d.log());
        assert!(
            d.log().contains("open with the previous image's key"),
            "{}",
            d.log()
        );
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

#[tokio::test]
async fn client_msg_upgrade_swaps_when_binary_changed() {
    let dir = PathBuf::from(format!("/tmp/p{:x}hb", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;

        // Nothing installed: refused, and nothing changes.
        let mut ctl = Client::connect(&d.sock()).await;
        ctl.send(&ClientMsg::UpgradeDaemon).await;
        match ctl.next().await {
            Some(ServerMsg::Error(e)) => assert!(e.contains("already current"), "{e}"),
            other => panic!("expected Error, got {other:?}"),
        }
        assert!(
            !d.argv().contains("--adopt"),
            "swapped onto the same binary"
        );
        assert_eq!(c.shell_pid(pane).await, shell);

        // An upgrade lands on disk: now it swaps.
        d.install(&exec, &wrapper(""), 0o755);
        ctl.send(&ClientMsg::UpgradeDaemon).await;
        match ctl.next().await {
            Some(ServerMsg::Ack) => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        ctl.until_eof().await;
        c.until_eof().await;
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        let mut c = assert_survived(&mut d, pane, shell, "PLYBEFORE").await;

        // The new image hashed the wrapper at startup: current again.
        c.send(&ClientMsg::UpgradeDaemon).await;
        loop {
            match c.next().await {
                Some(ServerMsg::Error(e)) => {
                    assert!(e.contains("already current"), "{e}");
                    break;
                }
                Some(_) => {}
                None => panic!("daemon hung up instead of refusing"),
            }
        }
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

#[tokio::test]
async fn handshake_mismatch_swaps_instead_of_exiting() {
    let dir = PathBuf::from(format!("/tmp/p{:x}hc", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;

        d.install(&exec, &wrapper(""), 0o755);
        let (_old, reply) = Client::hello_as(&d.sock(), "0.0.0-test").await;
        assert!(
            matches!(reply, ServerMsg::VersionMismatch { .. }),
            "got {reply:?}"
        );
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        assert_survived(&mut d, pane, shell, "PLYBEFORE").await;
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

/// Two windows of the new release arrive together (a relaunch with two
/// windows open). The first sets off the swap; the second must wait it
/// out, not fall back to persist-and-exit — that would end every shell
/// the swap is about to carry across.
#[tokio::test]
async fn a_second_mismatched_hello_during_a_swap_does_not_exit() {
    let dir = PathBuf::from(format!("/tmp/p{:x}hh", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;

        // A slow preflight holds the swap open long enough to land in.
        let gate = d.dir.join("preflight-started");
        let pre = format!(
            "if [ \"$1\" = --version ]; then touch '{}'; sleep 1; fi",
            gate.display()
        );
        d.install(&exec, &wrapper(&pre), 0o755);
        let (_first, reply) = Client::hello_as(&d.sock(), "0.0.0-test").await;
        assert!(
            matches!(reply, ServerMsg::VersionMismatch { .. }),
            "{reply:?}"
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !gate.exists() {
            assert!(Instant::now() < deadline, "preflight never ran");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (_second, reply) = Client::hello_as(&d.sock(), "0.0.0-test").await;
        assert!(
            matches!(reply, ServerMsg::VersionMismatch { .. }),
            "{reply:?}"
        );

        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        assert_survived(&mut d, pane, shell, "PLYBEFORE").await;
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

/// `ply __bridge` (a remote window's way in) learns the running daemon's
/// release from `<run>/version` instead of a `Hello`, which would make a
/// daemon of another release step aside. The file must name the image
/// that is running: written at start, rewritten by the image a hot-swap
/// execs (here over a stand-in for the previous release's line), and gone
/// once the daemon has stopped.
#[tokio::test]
async fn version_file_follows_the_daemon() {
    use std::os::unix::fs::PermissionsExt;
    let mut d = Daemon::spawn("v", None).await;
    let file = d.dir.join("ply/version");
    let want = format!("{} {}\n", env!("CARGO_PKG_VERSION"), PROTOCOL_VERSION);
    let wait_for = |want: String| {
        let file = file.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if std::fs::read_to_string(&file).ok().as_deref() == Some(want.as_str()) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "version file never said {want:?}: {:?}",
                    std::fs::read_to_string(&file)
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    let res = timeout(Duration::from_secs(60), async {
        wait_for(want.clone()).await;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the version file is the owner's only");

        // The previous release's line, then a swap: the new image says
        // which release it is.
        std::fs::write(&file, "0.0.0 0\n").unwrap();
        d.signal(libc::SIGUSR1);
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        wait_for(want.clone()).await;

        // A clean stop takes it away with the socket.
        d.signal(libc::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(10);
        while d.alive() {
            assert!(Instant::now() < deadline, "daemon did not stop");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!d.sock().exists(), "socket left behind");
        assert!(!file.exists(), "version file left behind a stopped daemon");
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

/// Nothing installed: a client from another release still gets today's
/// behaviour — the daemon persists and exits so it can start its own.
#[tokio::test]
async fn handshake_mismatch_with_nothing_installed_still_exits() {
    let dir = PathBuf::from(format!("/tmp/p{:x}hd", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let (_c, reply) = Client::hello_as(&d.sock(), "0.0.0-test").await;
    assert!(
        matches!(reply, ServerMsg::VersionMismatch { .. }),
        "got {reply:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.alive() {
        assert!(Instant::now() < deadline, "daemon did not exit");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!d.status().exists(), "no swap was attempted");
}

#[tokio::test]
async fn bad_exec_target_is_harmless() {
    let dir = PathBuf::from(format!("/tmp/p{:x}he", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut c).await;
        let mut ctl = Client::connect(&d.sock()).await;
        // 1. Not executable: refused by the preflight, before anything is
        //    touched.
        d.install(&exec, "not a binary\n", 0o644);
        let e = ctl.upgrade_refused().await;
        assert!(e.contains("upgrade failed"), "{e}");
        assert!(d.wait_status().await.starts_with("failed "));
        d.clear_status();

        // 2. Passes the preflight, then can't be exec'd: the wrapper
        //    revokes its own execute bit while answering `--version`. This
        //    fails *after* FD_CLOEXEC was cleared on every PTY master and
        //    the listener, so it must all be put back. The fds the
        //    preflight child inherits (it is spawned without closing any)
        //    are the witness: recorded here, before anything was cleared…
        let dir = d.dir.clone();
        let fds = |name: &str| {
            format!(
                "if [ \"$1\" = --version ]; then ls /dev/fd > '{}/{name}'; fi",
                dir.display()
            )
        };
        let revoke = format!("{}\nchmod 644 \"$0\"", fds("fds.before"));
        d.install(&exec, &wrapper(&revoke), 0o755);
        let e = ctl.upgrade_refused().await;
        assert!(e.contains("execv"), "{e}");
        assert!(d.wait_status().await.starts_with("failed "));
        d.clear_status();

        // Still serving, same shell, nothing left behind.
        assert!(d.alive());
        assert!(!d.manifest().exists(), "manifest left behind");
        assert!(!d.argv().contains("--adopt"));
        assert_eq!(c.shell_pid(pane).await, shell);

        // 3. …and here, by the next preflight. Had the failed exec left
        //    CLOEXEC cleared, this child would inherit the masters and the
        //    listener too. Then that swap goes through.
        d.install(&exec, &wrapper(&fds("fds.after")), 0o755);
        ctl.send(&ClientMsg::UpgradeDaemon).await;
        match ctl.next().await {
            Some(ServerMsg::Ack) => {}
            other => panic!("expected Ack, got {other:?}"),
        }
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        let before = std::fs::read_to_string(d.dir.join("fds.before")).unwrap();
        let after = std::fs::read_to_string(d.dir.join("fds.after")).unwrap();
        assert_eq!(before, after, "fds leaked into a child after a failed exec");
        assert_survived(&mut d, pane, shell, "PLYBEFORE").await;
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

#[tokio::test]
async fn adoption_survives_one_dead_pane() {
    let dir = PathBuf::from(format!("/tmp/p{:x}hf", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exec = dir.join("plyd2");
    std::fs::copy(bin_path(), &exec).unwrap();
    let mut d = Daemon::spawn_in(dir, Some(&exec)).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (keep, keep_shell) = shell_with_history(&mut c).await;
        c.send(&ClientMsg::SplitPane {
            from: keep,
            dir: SplitDir::Vertical,
            cmd: None,
            env: Vec::new(),
        })
        .await;
        let doomed = loop {
            c.next().await.expect("layout");
            if let Some(l) = &c.layout
                && let Some(p) = all_panes(l).into_iter().find(|p| *p != keep)
            {
                break p;
            }
        };
        let doomed_shell = c.shell_pid(doomed).await;
        // The split focused the new pane; the survivor is what a fresh
        // attach should land on.
        c.send(&ClientMsg::FocusPane { pane: keep }).await;

        // The doomed shell dies after the old image is gone and before the
        // new one adopts it: the exec'd wrapper kills it, then becomes
        // plyd. Nothing has reaped it; the new image must.
        let pre = format!("if [ \"$1\" = --adopt ]; then kill -9 {doomed_shell}; fi");
        d.install(&exec, &wrapper(&pre), 0o755);
        c.send(&ClientMsg::UpgradeDaemon).await;
        c.until_eof().await;
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());

        let mut c = assert_survived(&mut d, keep, keep_shell, "PLYBEFORE").await;
        // The dead pane is closed, by a PaneExit or by never being in the
        // layout this connection saw.
        let deadline = Instant::now() + Duration::from_secs(10);
        while all_panes(c.layout.as_ref().unwrap()).contains(&doomed) && !c.exits.contains(&doomed)
        {
            assert!(Instant::now() < deadline, "dead pane never closed");
            c.next().await.expect("connection closed");
        }
        // And reaped, not left a zombie.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let out = Command::new("/bin/ps")
                .args(["-o", "stat=", "-p", &doomed_shell.to_string()])
                .output()
                .unwrap();
            let stat = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if stat.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shell {doomed_shell} never reaped (stat {stat})"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

#[tokio::test]
async fn concurrent_clients_reconnect() {
    let mut d = Daemon::spawn("g", None).await;
    let res = timeout(Duration::from_secs(60), async {
        let mut a = Client::connect(&d.sock()).await;
        let (pane, shell) = shell_with_history(&mut a).await;
        let mut b = Client::connect(&d.sock()).await;
        let (pane_b, _) = b.attach().await;
        assert_eq!(pane_b, pane);

        d.signal(libc::SIGUSR1);
        // Through the whole swap, a connect never fails: it queues in the
        // listener's backlog. A refused connect is what makes `ply` spawn
        // a second daemon.
        let sock = d.sock();
        let status = d.status();
        let prober = tokio::spawn(async move {
            let mut attempts = 0;
            while !status.exists() {
                attempts += 1;
                if let Err(e) = UnixStream::connect(&sock).await {
                    return Err(format!("connect failed mid-swap: {e}"));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Ok(attempts)
        });
        a.until_eof().await;
        b.until_eof().await;
        let attempts = prober.await.unwrap().expect("connect never fails");
        assert!(attempts > 0);
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());

        let mut a = Client::reconnect(&d.sock()).await;
        let mut b = Client::reconnect(&d.sock()).await;
        assert_eq!(a.attach().await.0, pane);
        assert_eq!(b.attach().await.0, pane);
        assert_eq!(a.shell_pid(pane).await, shell);
        b.type_in(pane, "printf 'PLY%s\\n' BOTH").await;
        a.wait_for(pane, "PLYBOTH").await;
        b.wait_for(pane, "PLYBOTH").await;

        // Exactly one plyd serves this dir: the one we started, now
        // running the adopted image.
        let handoff = d.manifest();
        let out = Command::new("/usr/bin/pgrep")
            .args(["-f", &handoff.display().to_string()])
            .output()
            .unwrap();
        let pids: Vec<i32> = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect();
        assert_eq!(pids, vec![d.pid()]);
        assert!(d.alive());
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}

/// A command that is running when the daemon swaps reports, when it ends
/// on the new image, the time since it began on the old one and the
/// command line the old one was told: the new image's term is rebuilt
/// from the screen alone, so this is the manifest's doing. The window is
/// unfocused throughout, so its own pane counts as not looked at.
#[tokio::test]
async fn a_command_running_across_a_swap_still_reports_when_it_ends() {
    let d = Daemon::spawn("n", None).await;
    std::fs::write(d.dir.join("config.toml"), "[notify]\nmin_seconds = 1\n").unwrap();
    let res = timeout(Duration::from_secs(60), async {
        let mut c = Client::connect(&d.sock()).await;
        let (pane, _) = c.attach().await;
        c.send(&ClientMsg::WindowFocus { focused: false }).await;
        // /bin/sh with no rc: no integration, so the marks are ours.
        c.type_in(
            pane,
            r"printf '\033]133;C;cmdline_url=make%%20all\033\\'; printf 'PLY%s\n' STARTED",
        )
        .await;
        c.wait_for(pane, "PLYSTARTED").await;
        tokio::time::sleep(Duration::from_millis(1500)).await;

        d.signal(libc::SIGUSR1);
        c.until_eof().await;
        assert!(d.wait_status().await.starts_with("ok "), "{}", d.log());
        let mut c = Client::reconnect(&d.sock()).await;
        let (again, _) = c.attach().await;
        assert_eq!(again, pane);
        c.send(&ClientMsg::WindowFocus { focused: false }).await;
        c.type_in(pane, r"printf '\033]133;D;2\033\\'").await;
        let (mut notice, mut marked) = (None, false);
        while notice.is_none() || !marked {
            match c.next().await.expect("connection closed") {
                ServerMsg::Notice(n) => notice = Some(n),
                ServerMsg::Marks(m) => {
                    marked = m
                        .iter()
                        .any(|m| m.pane == pane && m.mark == ply_protocol::Mark::Failed)
                }
                _ => {}
            }
        }
        let n = notice.unwrap();
        assert_eq!((n.pane, n.session.as_str()), (pane, SESSION));
        match n.kind {
            ply_protocol::NoticeKind::Done { exit, secs, cmd } => {
                assert_eq!((exit, cmd.as_str()), (Some(2), "make all"));
                assert!(secs >= 1, "the time before the swap counts: {secs}");
            }
            other => panic!("{other:?}"),
        }
    })
    .await;
    res.unwrap_or_else(|_| panic!("timed out; log:\n{}", d.log()));
}
