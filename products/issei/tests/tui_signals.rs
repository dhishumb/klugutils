//! The TUI ended by anything but `q` tears down as `q` does: SIGHUP (a
//! terminal tab closed), SIGTERM (a kill), the controlling terminal lost
//! (its pty master closed: the kernel's SIGHUP, then EIO), and a
//! terminal lost that is not the controlling one (no SIGHUP at all: on
//! macOS only a `poll` that asks for input sees the hang-up). Every case
//! is a real `issei --projects` (the flag accepted and ignored: one
//! layout) on a pty of its own, a run started from the run tab's
//! profiles by keys, then the signal: the app's process is
//! gone, its port closed, the `.env` back byte for byte with no backup
//! left, the run journalled as ended, issei exited 0.

use std::{
    io::{Read, Write},
    os::{fd::AsFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use issei::{
    db::Db,
    model::{App as StoredApp, AppKind, AppRole, EnvName, Mode, Profile, Project},
};
use nix::{
    pty::{OpenptyResult, Winsize, openpty},
    sys::signal::{Signal, kill, killpg},
    unistd::Pid,
};

/// The `.env` there before the run: odd on purpose (a comment, no
/// final newline), so "restored" means byte for byte.
const ORIGINAL: &[u8] = b"# theirs\nORIGINAL=1\nNO_NEWLINE=x";

fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 21000 + (std::process::id() % 400) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        if issei::launch::ports::is_free(port) {
            return port;
        }
    }
}

fn port_open(port: u16) -> bool {
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

fn alive(pid: u32) -> bool {
    kill(Pid::from_raw(pid as i32), None).is_ok()
}

fn until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A store with project `p` (one service `svc`: `issei fake listen`)
/// and a profile `aaa svc` that runs it.
fn store(home: &Path, repo: &Path, port: u16) {
    std::fs::create_dir_all(repo).unwrap();
    std::fs::write(repo.join(".env"), ORIGINAL).unwrap();
    let db = Db::open(home).unwrap();
    let mut a = StoredApp::new("svc", ".", AppKind::Custom);
    a.role = AppRole::Service;
    a.default_port = Some(port);
    a.port_key = Some("PORT".into());
    a.run = vec![
        env!("CARGO_BIN_EXE_issei").to_string(),
        "fake".into(),
        "listen".into(),
        "{port}".into(),
    ];
    let mut p = Project {
        id: None,
        slug: "p".into(),
        name: "p".into(),
        root: repo.to_path_buf(),
        apps: vec![a],
        added_at: String::new(),
    };
    db.insert_project(&mut p).unwrap();
    let mut prof = Profile {
        id: None,
        name: "aaa svc".into(),
        env: EnvName::Local,
        db_env: None,
        mode: Mode::Run,
        apps: vec![("p".into(), "svc".into())],
        created_at: String::new(),
        default: false,
    };
    db.save_profile(&mut prof).unwrap();
}

/// issei on a pty, and what it drew. Dropped: anything still running
/// is killed (issei and the app's group), so a failed test leaves
/// nothing behind.
struct Tui {
    child: Child,
    master: Option<std::fs::File>,
    screen: Arc<Mutex<Vec<u8>>>,
    app_pid: Option<u32>,
    /// The reader's own copy of the master: it lets go when asked, so
    /// the master can really close.
    stop_reader: Arc<AtomicBool>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Tui {
    fn drop(&mut self) {
        if let Some(p) = self.app_pid
            && alive(p)
        {
            let _ = killpg(Pid::from_raw(p as i32), Signal::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Tui {
    /// `controlling`: the pty is issei's controlling terminal (a session
    /// of its own, as a terminal emulator starts a shell); else it is
    /// only its stdin / stdout / stderr, and losing it sends no SIGHUP.
    fn start(home: &Path, controlling: bool) -> Tui {
        let OpenptyResult { master, slave } = openpty(
            &Winsize {
                ws_row: 36,
                ws_col: 120,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
            None,
        )
        .unwrap();
        // openpty's descriptors are inherited by default: issei (and
        // its app) would hold the master open and never lose the
        // terminal. Close-on-exec on both, under the lock every test of
        // this binary takes, so no other spawn sees them meanwhile.
        for o in [&master, &slave] {
            nix::fcntl::fcntl(
                o,
                nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
            )
            .unwrap();
        }
        let fd = |o: &std::os::fd::OwnedFd| Stdio::from(o.try_clone().unwrap());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.arg("--projects")
            .env("ISSEI_HOME", home)
            .env("TERM", "xterm-256color")
            .stdin(fd(&slave))
            .stdout(fd(&slave))
            .stderr(fd(&slave));
        // SAFETY: only async-signal-safe calls between fork and exec: a
        // session of its own with the pty as its controlling terminal,
        // as a terminal emulator starts a shell.
        if controlling {
            unsafe {
                cmd.pre_exec(|| {
                    nix::unistd::setsid().map_err(std::io::Error::from)?;
                    if nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let child = cmd.spawn().unwrap();
        drop(slave);
        let master = std::fs::File::from(master);
        let screen = Arc::new(Mutex::new(Vec::new()));
        let mut reader = master.try_clone().unwrap();
        let sink = screen.clone();
        let stop_reader = Arc::new(AtomicBool::new(false));
        let stop = stop_reader.clone();
        let reader = std::thread::spawn(move || {
            use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
            let mut buf = [0u8; 8192];
            while !stop.load(Ordering::SeqCst) {
                let mut fds = [PollFd::new(reader.as_fd(), PollFlags::POLLIN)];
                match poll(&mut fds, PollTimeout::from(100u16)) {
                    Ok(0) => continue,
                    Ok(_) => {}
                    Err(_) => break,
                }
                // Ends on EOF / EIO once the last slave holder is gone.
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&buf[..n]),
                }
            }
        });
        Tui {
            child,
            master: Some(master),
            screen,
            app_pid: None,
            stop_reader,
            reader: Some(reader),
        }
    }

    fn drew(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.screen.lock().unwrap()).contains(text)
    }

    fn keys(&mut self, s: &str) {
        let m = self.master.as_mut().unwrap();
        m.write_all(s.as_bytes()).unwrap();
        m.flush().unwrap();
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Wait for issei's exit, at most `secs`.
    fn exit(&mut self, secs: u64) -> std::process::ExitStatus {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                return s;
            }
            assert!(Instant::now() < end, "issei did not exit");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

enum End {
    Signal(Signal),
    /// The pty master closed: the controlling terminal is gone.
    TerminalLost,
    /// The pty master closed, the pty not being issei's controlling
    /// terminal: no SIGHUP comes.
    UncontrolledTerminalLost,
}

/// One pty test at a time (see [`Tui::start`]).
static SERIAL: Mutex<()> = Mutex::new(());

fn torn_down_by(end: End) {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (home, repo) = (base.join("home"), base.join("p"));
    let port = free_port();
    store(&home, &repo, port);
    let env = repo.join(".env");
    let bak: PathBuf = issei::launch::envwrite::backup_path(&env);

    let controlling = !matches!(end, End::UncontrolledTerminalLost);
    let mut tui = Tui::start(&home, controlling);
    until("the projects screen", 30, || tui.drew("projects ("));
    tui.keys("2");
    until("the run tab's profiles", 10, || tui.drew("aaa svc"));
    tui.keys("\r");
    until("the app up", 30, || port_open(port));
    assert_ne!(std::fs::read(&env).unwrap(), ORIGINAL, "the run's .env");
    assert!(bak.exists());
    let db = Db::open(&home).unwrap();
    let open = db.runs_open().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].owner_pid, Some(tui.pid()));
    let app_pid = open[0].pids[0].pid;
    tui.app_pid = Some(app_pid);
    assert!(alive(app_pid));

    let restored_screen = match end {
        End::Signal(sig) => {
            kill(Pid::from_raw(tui.pid() as i32), sig).unwrap();
            true
        }
        End::TerminalLost | End::UncontrolledTerminalLost => {
            // Every copy of the master closed: the terminal is gone.
            tui.stop_reader.store(true, Ordering::SeqCst);
            tui.reader.take().unwrap().join().unwrap();
            tui.master = None;
            false
        }
    };
    // Seen within seconds of the loss (the stop watcher's grace, then the
    // app's stop), not only when a signal comes later.
    let lost = Instant::now();
    let status = tui.exit(30);
    assert!(status.success(), "{status:?}");
    assert!(
        lost.elapsed() < Duration::from_secs(10),
        "issei took {:?} to tear down",
        lost.elapsed()
    );
    // The app's group is stopped, its port closed.
    until("the app gone", 10, || !alive(app_pid));
    assert!(!port_open(port));
    // The `.env` is the one that was there; no backup is left.
    assert_eq!(std::fs::read(&env).unwrap(), ORIGINAL);
    assert!(!bak.exists(), "{} left", bak.display());
    // The journal: the run ended, nothing left to restore.
    assert!(db.runs_open().unwrap().is_empty());
    let plans = issei::launch::envwrite::restore_plan(&db).unwrap();
    assert!(plans.is_empty(), "{plans:?}");
    // A terminal that is still there is handed back as it was: the
    // alternate screen left.
    if restored_screen {
        let out = tui.screen.lock().unwrap().clone();
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("\u{1b}[?1049l"),
            "the alternate screen was not left"
        );
    }
    tui.app_pid = None;
}

#[test]
fn sighup_stops_the_run_and_puts_the_env_back() {
    torn_down_by(End::Signal(Signal::SIGHUP));
}

#[test]
fn sigterm_stops_the_run_and_puts_the_env_back() {
    torn_down_by(End::Signal(Signal::SIGTERM));
}

#[test]
fn losing_the_terminal_stops_the_run_and_puts_the_env_back() {
    torn_down_by(End::TerminalLost);
}

#[test]
fn losing_a_terminal_that_is_not_the_controlling_one_stops_the_run_and_puts_the_env_back() {
    torn_down_by(End::UncontrolledTerminalLost);
}
