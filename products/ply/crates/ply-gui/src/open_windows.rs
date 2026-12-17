//! Which session a bare `ply` opens, and the record that makes it right
//! after a restart.
//!
//! A bare launch used to open the last-used session whatever else was on
//! it. macOS relaunches every Plyterm window after a restart, each a bare
//! `ply` in the same second, so two windows came back on one session,
//! sized to the smaller of them (plyd's rule for a shared session), and
//! the other sessions stayed closed. Now a bare launch takes the last
//! session only when no window is on it ([`choose`]), and the choice and
//! the attach happen under one lock ([`attach_bare`]), so two windows
//! starting together can't both see a session free.
//!
//! `open_windows` in ply's folder remembers which sessions had a window:
//! one line per window, `<pid> <session>`, the most recent attach first.
//! A window writes its line when it attaches ([`claim`]) and removes it
//! when the user closes it ([`release`]). A window ended by a logout, a
//! restart or a kill leaves its line, and those are the sessions the
//! relaunched windows come back on. An explicit session (`ply attach`,
//! `$PLY_SESSION`, a window following its daemon) is attached as asked,
//! shared or not: sharing on purpose stays possible.

use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use ply_protocol::{ClientMsg, ServerMsg, SessionInfo, read_frame, write_frame};
use tokio::net::UnixStream;

/// Lines kept. Each restart can leave one per window whose pid came back
/// as another process; this keeps that from growing for ever.
const MAX_ENTRIES: usize = 64;

/// The record, in ply's folder.
pub fn record_path() -> PathBuf {
    ply_config::paths::in_home("open_windows")
}

/// The lock a bare launch holds from asking plyd what is open to being
/// attached: beside plyd's socket, so it is shared by exactly the windows
/// of one daemon.
pub fn attach_lock_path() -> PathBuf {
    ply_config::paths::run_dir().join("attach.lock")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub session: String,
}

/// Every line of the record, most recent attach first. Some are windows
/// that have gone, and a gone window's pid may be another process now.
pub fn recorded_windows(path: &Path) -> Vec<Entry> {
    parse(&std::fs::read_to_string(path).unwrap_or_default())
}

fn parse(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let (pid, session) = l.split_once(' ')?;
            Some(Entry {
                pid: pid.parse().ok()?,
                session: session.to_string(),
            })
        })
        .filter(|e| !e.session.is_empty())
        .collect()
}

fn render(entries: &[Entry]) -> String {
    entries
        .iter()
        .map(|e| format!("{} {}\n", e.pid, e.session))
        .collect()
}

/// Is `pid` a running process? Signal 0 checks without sending; EPERM
/// means it exists under another user.
fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill with signal 0 only checks that the pid exists.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Lock `file` (flock, exclusive), waiting at most `wait`. `false` when
/// someone else held it all that time or the lock failed.
fn lock_within(file: &std::fs::File, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return true,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return false,
        }
    }
}

/// Read, change and write the record under its lock. Best effort: a
/// window that can't keep its record is still a working window.
fn update(path: &Path, change: impl FnOnce(&mut Vec<Entry>)) {
    let result = (|| -> std::io::Result<()> {
        let mut f = ply_config::private::open_rw(path)?;
        if !lock_within(&f, Duration::from_secs(1)) {
            return Err(std::io::Error::other("locked by another window"));
        }
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        let mut entries = parse(&text);
        change(&mut entries);
        entries.truncate(MAX_ENTRIES);
        let out = render(&entries);
        if out != text {
            f.set_len(0)?;
            f.rewind()?;
            f.write_all(out.as_bytes())?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        tracing::warn!(error = %e, ?path, "couldn't update the open-windows record");
    }
}

/// Window `pid` is now on `session`. It replaces the line of a window
/// that is gone (it is that window, come back), else adds one, first.
pub fn claim(path: &Path, pid: u32, session: &str) {
    update(path, |entries| {
        entries.retain(|e| e.pid != pid);
        if let Some(i) = entries
            .iter()
            .position(|e| e.session == session && !alive(e.pid))
        {
            entries.remove(i);
        }
        entries.insert(
            0,
            Entry {
                pid,
                session: session.to_string(),
            },
        );
    });
}

/// Window `pid` was closed by the user: its session is no longer one to
/// bring back.
pub fn release(path: &Path, pid: u32) {
    update(path, |entries| entries.retain(|e| e.pid != pid));
}

/// The sessions that had a window, most recent first, each once.
fn recorded_sessions(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for e in parse(&text) {
        if !out.contains(&e.session) {
            out.push(e.session);
        }
    }
    out
}

/// Whether a window that is exiting forgets its session: yes when the
/// user closed or quit it, no when it is going for `restart now` (it
/// comes straight back) or because the Mac is logging out, restarting or
/// shutting down (macOS brings it back). Nor when it closed because plyd
/// ended its session (the last shell exited): that can be the first sign
/// of a logout, ahead of the quit event `session_is_ending` looks for, and
/// then plyd keeps the session on disk for the window to come back on.
/// A session really ended is gone from plyd's list, which `choose` skips,
/// so the line costs nothing.
pub fn forget_on_exit(restarting: bool, session_ended: bool, system_ending: bool) -> bool {
    !restarting && !session_ended && !system_ending
}

/// The session a bare launch opens. `base` is what it always opened
/// (the last session, else `default`) and stays the answer while no
/// window is on it, existing or not. Then a session that had a window
/// (`had`, most recent first) and has none now, still there: a window
/// macOS relaunched after a restart comes back where one was. Then any
/// session with no window, the most recently used first. With a window
/// on every session, a new one (`default`, else `default-2`, …): a fresh
/// shell in a new window, never half of a shared one.
pub fn choose(base: &str, had: &[String], sessions: &[SessionInfo]) -> String {
    let find = |n: &str| sessions.iter().find(|s| s.name == n);
    if find(base).is_none_or(|s| s.clients == 0) {
        return base.to_string();
    }
    if let Some(h) = had.iter().find(|h| find(h).is_some_and(|s| s.clients == 0)) {
        return h.clone();
    }
    let mut idle: Option<&SessionInfo> = None;
    for s in sessions.iter().filter(|s| s.clients == 0) {
        if idle.is_none_or(|i| s.last_used > i.last_used) {
            idle = Some(s);
        }
    }
    if let Some(s) = idle {
        return s.name.clone();
    }
    std::iter::once("default".to_string())
        .chain((2..).map(|n| format!("default-{n}")))
        .find(|n| find(n).is_none())
        .expect("an unused name")
}

/// Where a bare launch keeps its lock and reads the record.
#[derive(Clone, Debug)]
pub struct Places {
    pub lock: PathBuf,
    pub record: PathBuf,
}

impl Places {
    pub fn real() -> Self {
        Self {
            lock: attach_lock_path(),
            record: record_path(),
        }
    }
}

/// Take the attach lock, waiting at most 10 s. Without it (another
/// window stuck holding it, or no lock file to be had) the launch goes
/// on unlocked: a window on a shared session beats no window.
async fn attach_lock(path: &Path) -> Option<std::fs::File> {
    let f = match ply_config::private::open_rw(path) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, ?path, "no attach lock; choosing without it");
            return None;
        }
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match f.try_lock() {
            Ok(()) => return Some(f),
            Err(std::fs::TryLockError::WouldBlock) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => {
                tracing::warn!(error = %e, ?path, "attach lock not taken; choosing without it");
                return None;
            }
        }
    }
}

/// A bare launch on a connected, greeted `stream`: under the attach lock,
/// ask plyd which sessions have windows, [`choose`], attach, and wait
/// for the answer, so the next window to look counts this one. Every
/// frame read on the way goes to `forward`, the `Attached` (or `Error`)
/// last. Returns the session asked for.
pub async fn attach_bare(
    stream: &mut UnixStream,
    places: &Places,
    base: &str,
    cols: u16,
    rows: u16,
    mut forward: impl FnMut(ServerMsg),
) -> Result<String> {
    let _lock = attach_lock(&places.lock).await;
    write_frame(stream, &ClientMsg::ListSessions).await?;
    let sessions = loop {
        match read_frame::<_, ServerMsg>(stream).await? {
            ServerMsg::Sessions(list) => {
                forward(ServerMsg::Sessions(list.clone()));
                break list;
            }
            other => forward(other),
        }
    };
    let name = choose(base, &recorded_sessions(&places.record), &sessions);
    if name != base {
        tracing::info!(%base, session = %name, "a window is on the last session; opening another");
    }
    write_frame(
        stream,
        &ClientMsg::Attach {
            session: name.clone(),
            cols,
            rows,
        },
    )
    .await?;
    loop {
        let msg: ServerMsg = read_frame(stream).await?;
        let done = matches!(msg, ServerMsg::Attached { .. } | ServerMsg::Error(_));
        forward(msg);
        if done {
            return Ok(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, clients: u32, last_used: u64) -> SessionInfo {
        SessionInfo {
            name: name.into(),
            pane_count: 1,
            attached: true,
            panes: Vec::new(),
            windows: Vec::new(),
            clients,
            last_used,
            cols: 80,
            rows: 24,
            focused_at: 0,
        }
    }

    /// A fresh folder of this test's own.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ply-ow-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_lone_bare_launch_opens_the_last_session() {
        let s = [info("dev", 0, 5), info("other", 0, 9)];
        assert_eq!(choose("dev", &names(&["other"]), &s), "dev");
        // Gone, or never made: created, as before.
        assert_eq!(choose("gone", &names(&["other"]), &s), "gone");
        assert_eq!(choose("default", &[], &[]), "default");
    }

    #[test]
    fn with_a_window_on_it_the_next_one_had_a_window_and_has_none() {
        let s = [
            info("claude-dev", 1, 9),
            info("claude-scratch", 0, 0),
            info("editor", 0, 0),
            info("old", 0, 7),
        ];
        // The user's restart: two relaunched windows, the second one
        // comes back on the session its window was on, not the shared one.
        assert_eq!(
            choose(
                "claude-dev",
                &names(&["claude-dev", "editor", "claude-scratch"]),
                &s
            ),
            "editor"
        );
        // A recorded session that is gone, or has a window, is passed over.
        assert_eq!(
            choose(
                "claude-dev",
                &names(&["deleted", "claude-dev", "claude-scratch"]),
                &s
            ),
            "claude-scratch"
        );
    }

    #[test]
    fn nothing_recorded_free_then_the_most_recent_idle_then_a_new_session() {
        let s = [info("a", 1, 9), info("b", 0, 3), info("c", 0, 4)];
        assert_eq!(choose("a", &names(&["a"]), &s), "c");
        // Never used since the daemon started (after a restart): the
        // daemon's order, by name.
        let s = [info("a", 1, 0), info("b", 0, 0), info("c", 0, 0)];
        assert_eq!(choose("a", &[], &s), "b");
        // A window on every session: a new one, never a duplicate.
        let s = [info("a", 1, 0), info("default", 2, 0)];
        assert_eq!(choose("a", &[], &s), "default-2");
        let s = [info("a", 1, 0)];
        assert_eq!(choose("a", &[], &s), "default");
    }

    #[test]
    fn the_record_follows_windows_and_forgets_closed_ones() {
        let dir = scratch("claim");
        let path = dir.join("open_windows");
        let me = std::process::id();
        // A pid that has certainly gone: a child that already exited.
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let gone = child.id();
        child.wait().unwrap();

        // Left by a window from before a restart.
        std::fs::write(&path, format!("{gone} editor\n")).unwrap();
        claim(&path, me, "dev");
        assert_eq!(recorded_sessions(&path), names(&["dev", "editor"]));
        // The same window switching session moves its line, first.
        claim(&path, me, "editor");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{me} editor\n"),
            "took the gone window's place"
        );
        // A live window's line is not taken over: two live windows on a
        // shared session are two lines.
        let other = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        std::fs::write(&path, format!("{} dev\n", other.id())).unwrap();
        claim(&path, me, "dev");
        assert_eq!(parse(&std::fs::read_to_string(&path).unwrap()).len(), 2);
        // Closed by the user: its session is forgotten…
        release(&path, me);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{} dev\n", other.id())
        );
        // …a logout, a restart or `restart now` keeps it, and so does a
        // window whose session ended under it (which may be the logout).
        assert!(forget_on_exit(false, false, false));
        assert!(!forget_on_exit(false, false, true));
        assert!(!forget_on_exit(true, false, false));
        assert!(!forget_on_exit(false, true, false));
        let mut other = other;
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_record_is_capped_and_ignores_junk() {
        let dir = scratch("cap");
        let path = dir.join("open_windows");
        let junk: String = (0..100)
            .map(|i| format!("{} s{i}\nnot a line\n", 1_000_000 + i))
            .collect();
        std::fs::write(&path, junk).unwrap();
        claim(&path, std::process::id(), "dev");
        let entries = parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(entries[0].session, "dev");
        assert_eq!(
            parse("12 two words\n"),
            vec![Entry {
                pid: 12,
                session: "two words".into()
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use std::os::unix::fs::PermissionsExt;

    /// Spawn plyd on scratch paths; killed and cleaned up on drop.
    struct Daemon(std::process::Child, PathBuf);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    fn spawn_daemon(tag: &str) -> Daemon {
        let exe = std::env::current_exe().unwrap();
        let plyd = exe
            .ancestors()
            .map(|d| d.join("plyd"))
            .find(|p| p.is_file())
            .expect("build plyd first: cargo build -p ply-daemon");
        let dir = PathBuf::from(format!("/tmp/p{:x}{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        Daemon(child, dir)
    }

    async fn connect(sock: &Path) -> UnixStream {
        for _ in 0..250 {
            if let Ok(s) = UnixStream::connect(sock).await
                && let Ok((s, ServerMsg::Hello(_))) = crate::client::hello(s).await
            {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("plyd never answered at {sock:?}");
    }

    async fn list(sock: &Path) -> Vec<SessionInfo> {
        let mut s = connect(sock).await;
        write_frame(&mut s, &ClientMsg::ListSessions).await.unwrap();
        loop {
            if let ServerMsg::Sessions(l) = read_frame(&mut s).await.unwrap() {
                return l;
            }
        }
    }

    fn clients(l: &[SessionInfo], name: &str) -> u32 {
        l.iter().find(|s| s.name == name).map_or(0, |s| s.clients)
    }

    /// A bare launch on its own stream, as a window does it; the stream
    /// is the window, attached until dropped.
    async fn bare(sock: &Path, places: &Places, base: &str) -> (String, UnixStream) {
        let mut s = connect(sock).await;
        let mut last = None;
        let name = attach_bare(&mut s, places, base, 80, 24, |m| last = Some(m))
            .await
            .unwrap();
        assert!(
            matches!(&last, Some(ServerMsg::Attached { session, .. }) if *session == name),
            "ends on its Attached: {last:?}"
        );
        (name, s)
    }

    /// Against a real plyd: a lone bare launch takes the last session; a
    /// second, while the first is attached, takes a session that had a
    /// window; two at once take two different sessions; an explicit
    /// attach still shares.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn bare_launches_never_double_up_and_explicit_attach_still_shares() {
        let daemon = spawn_daemon("ow");
        let sock = daemon.1.join("ply/sock");
        let places = Places {
            lock: daemon.1.join("ply/attach.lock"),
            record: daemon.1.join("open_windows"),
        };
        let run = async {
            // Two saved sessions with no window, as after a restart.
            for name in ["editor", "scratch"] {
                let mut s = connect(&sock).await;
                let attach = ClientMsg::Attach {
                    session: name.into(),
                    cols: 80,
                    rows: 24,
                };
                write_frame(&mut s, &attach).await.unwrap();
                while !matches!(
                    read_frame(&mut s).await.unwrap(),
                    ServerMsg::Attached { .. }
                ) {}
            }
            // Their windows gone, as plyd sees it.
            loop {
                let l = list(&sock).await;
                if ["editor", "scratch"].iter().all(|n| clients(&l, n) == 0) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // What the windows from before the restart left: editor
            // attached last, then scratch.
            std::fs::write(&places.record, "999991 editor\n999992 scratch\n").unwrap();

            let (first, _w1) = bare(&sock, &places, "dev").await;
            assert_eq!(first, "dev", "a lone bare launch opens the last session");
            let (second, _w2) = bare(&sock, &places, "dev").await;
            assert_eq!(second, "editor", "the next had a window and has none");

            // Two at once, as macOS relaunches them: never the same one.
            let (a, b) = tokio::join!(
                tokio::spawn({
                    let (sock, places) = (sock.clone(), places.clone());
                    async move { bare(&sock, &places, "dev").await }
                }),
                tokio::spawn({
                    let (sock, places) = (sock.clone(), places.clone());
                    async move { bare(&sock, &places, "dev").await }
                }),
            );
            let ((a, _w3), (b, _w4)) = (a.unwrap(), b.unwrap());
            let mut got = [a.clone(), b.clone()];
            got.sort();
            assert_eq!(got, ["default".to_string(), "scratch".to_string()]);

            let l = list(&sock).await;
            for n in ["dev", "editor", "scratch", "default"] {
                assert_eq!(clients(&l, n), 1, "{n}: one window each: {l:?}");
            }

            // `ply attach dev`: shares on purpose.
            let mut w5 = connect(&sock).await;
            let attach = ClientMsg::Attach {
                session: "dev".into(),
                cols: 80,
                rows: 24,
            };
            write_frame(&mut w5, &attach).await.unwrap();
            while !matches!(
                read_frame(&mut w5).await.unwrap(),
                ServerMsg::Attached { .. }
            ) {}
            assert_eq!(clients(&list(&sock).await, "dev"), 2);
        };
        tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .expect("timed out");
        drop(daemon);
    }
}
