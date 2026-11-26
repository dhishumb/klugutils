//! `ply window heal`: put a window right from outside it.
//!
//! On 2026-11-25 a window on Linux drew at the wrong size and seemed deaf
//! to keys until something resized it. The window now checks its own size
//! (focus in, a suboptimal frame, every 5 s), but the terminal must always
//! be recoverable, so there is also a way to force it from another
//! terminal, an ssh login or a text console, without losing a shell.
//!
//! `ply window heal [session]` sends SIGUSR2 to the windows the
//! open-windows record lists (`open_windows`), after checking each pid is
//! still a `ply` window of this user: a gone window's pid can be anything
//! now. The window catches it on a thread of its own ([`start`]) and posts
//! `UserEvent::Heal`, which reconfigures the surface whatever size it
//! thinks it is, lets go of held keys, leaves any key mode and redraws.
//! The wake-up alone also makes the event loop read whatever X events were
//! waiting. `--reopen` ends the window instead (SIGTERM) and prints the
//! `ply attach` that opens a fresh one; the shells live in plyd and carry
//! on. Neither talks to plyd, so neither waits on a busy daemon or can
//! trip its version check, and neither ever signals it.
//!
//! A window from before this command has no handler: SIGUSR2's default
//! action ends it, exactly as `--reopen` would, and its shells survive.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::open_windows::{self, Entry};

// ---- the window's side ----

/// Catch SIGUSR2 from now on, on `rt`. tokio's handler only writes to a
/// pipe, so nothing in signal context allocates or locks.
fn listen(rt: &tokio::runtime::Runtime) -> std::io::Result<Signal> {
    let _in = rt.enter();
    signal(SignalKind::user_defined2())
}

/// Call `post` once per SIGUSR2 until it says the window is gone.
async fn forward(mut sig: Signal, mut post: impl FnMut() -> bool) {
    while sig.recv().await.is_some() {
        if !post() {
            return;
        }
    }
}

/// Start answering `ply window heal`: SIGUSR2 is caught before this
/// returns, and each one calls `post` (which wakes the event loop) on a
/// thread of its own, so a busy daemon connection can't hold it up.
pub fn start(post: impl FnMut() -> bool + Send + 'static) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .context("build the heal runtime")?;
    let sig = listen(&rt).context("catch SIGUSR2")?;
    std::thread::Builder::new()
        .name("ply-heal".into())
        .spawn(move || rt.block_on(forward(sig, post)))
        .context("spawn the heal thread")?;
    Ok(())
}

// ---- `ply window …` ----

const USAGE: &str = "usage: ply window heal [--reopen] [session]";

pub fn window(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("heal") => heal(&args[1..]),
        Some("-h" | "--help" | "help") => {
            print_heal_help();
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

fn print_heal_help() {
    println!("{USAGE}");
    println!();
    println!("  For a window drawing at the wrong size or deaf to keys. Run it from");
    println!("  anywhere: another terminal, ssh, a text console. It never talks to");
    println!("  plyd and never signals it; every shell keeps running.");
    println!();
    println!("  heal [session]           tell the window(s) on session (every window");
    println!("                           without one) to redraw at their real size,");
    println!("                           let go of held keys and leave any key mode");
    println!("  heal --reopen [session]  close the window(s) instead (SIGTERM) and");
    println!("                           print the `ply attach` that opens a new one");
    println!();
    println!("  A window older than this command has no heal in it: heal closes it,");
    println!("  as --reopen would. Its shells survive; `ply attach <session>` reopens.");
}

fn heal(args: &[String]) -> Result<()> {
    let mut reopen = false;
    let mut session: Option<&str> = None;
    for a in args {
        match a.as_str() {
            "--reopen" => reopen = true,
            "-h" | "--help" => {
                print_heal_help();
                return Ok(());
            }
            s if s.starts_with('-') => bail!("unknown option {s}\n{USAGE}"),
            s if session.is_none() => session = Some(s),
            _ => bail!("{USAGE}"),
        }
    }
    let uid = unsafe { libc::getuid() };
    let mut windows = Vec::new();
    for e in open_windows::recorded_windows(&open_windows::record_path()) {
        if session.is_some_and(|s| s != e.session) {
            continue;
        }
        match judge(read_proc(e.pid).as_ref(), uid) {
            Verdict::Gone => {}
            Verdict::Other(what) => println!(
                "{}  pid {}: that window has gone and the pid is {what} now; left alone",
                e.session, e.pid
            ),
            Verdict::Window => windows.push(e),
        }
    }
    if windows.is_empty() {
        match session {
            Some(s) => bail!(
                "no open ply window on {s}; `ply attach {}` opens one",
                shell_word(s)
            ),
            None => bail!("no open ply window"),
        }
    }
    let sig = if reopen { libc::SIGTERM } else { libc::SIGUSR2 };
    let mut sent = Vec::new();
    for e in windows {
        // Never 0 or negative: kill(2) would take those as process groups.
        let pid = libc::pid_t::try_from(e.pid).ok().filter(|p| *p > 1);
        // SAFETY: plain kill(2) on a pid just checked to be our window.
        if pid.is_some_and(|p| unsafe { libc::kill(p, sig) } == 0) {
            sent.push(e);
        } else {
            let err = std::io::Error::last_os_error();
            println!("{}  window {}: couldn't signal it: {err}", e.session, e.pid);
        }
    }
    // A heal leaves a window running; a SIGTERM (or SIGUSR2 to a window
    // from before heal) ends it, and does so at once.
    let gone = wait_gone(&sent, if reopen { 2000 } else { 500 });
    for (e, gone) in sent.iter().zip(gone) {
        let attach = format!("ply attach {}", shell_word(&e.session));
        let pid = e.pid;
        let s = &e.session;
        match (reopen, gone) {
            (false, false) => println!("{s}  window {pid}: asked to heal"),
            (false, true) => println!(
                "{s}  window {pid}: closed (it is older than `ply window heal`); \
                 its shells run on in plyd: {attach}"
            ),
            (true, true) => {
                println!("{s}  window {pid}: closed; its shells run on in plyd: {attach}")
            }
            (true, false) => println!(
                "{s}  window {pid}: still running after SIGTERM; `kill -KILL {pid}` ends it, then {attach}"
            ),
        }
    }
    Ok(())
}

/// For each window, whether it has exited within `ms`.
fn wait_gone(windows: &[Entry], ms: u64) -> Vec<bool> {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        let gone: Vec<bool> = windows.iter().map(|e| read_proc(e.pid).is_none()).collect();
        if gone.iter().all(|g| *g) || Instant::now() >= deadline {
            return gone;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A word a shell reads back as `s`.
fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.+:@/=,%".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

// ---- is that pid still the window? ----

/// What a pid is now, as far as heal cares.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Proc {
    uid: u32,
    /// The executable, or empty when it can't be read (a zombie, another
    /// user's process).
    exe: PathBuf,
    /// The arguments after argv[0].
    args: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// No such process: the window has gone.
    Gone,
    /// Something else has the pid now.
    Other(&'static str),
    Window,
}

/// Is `p` a ply window of user `uid`? A recorded pid outlives its window,
/// and the pid comes back as anything: a process of another user, a shell,
/// or `ply __keep` holding a command in a pane, which a SIGUSR2 would end.
fn judge(p: Option<&Proc>, uid: u32) -> Verdict {
    let Some(p) = p else {
        return Verdict::Gone;
    };
    if p.uid != uid {
        return Verdict::Other("another user's process");
    }
    if p.exe.file_name().is_none_or(|n| n != "ply") {
        return Verdict::Other("another program");
    }
    if !window_args(&p.args) {
        return Verdict::Other("another ply command");
    }
    Verdict::Window
}

/// Whether `ply <args>` opens a window: bare `ply`, `ply attach …`, either
/// after `-f`. macOS once added `-psn_…` to apps it launched.
fn window_args(args: &[String]) -> bool {
    let mut a = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("-psn_"));
    match a.next() {
        None | Some("attach") => true,
        Some("-f" | "--foreground") => matches!(a.next(), None | Some("attach")),
        Some(_) => false,
    }
}

/// What `pid` is, or `None` when there is no such process.
#[cfg(target_os = "linux")]
fn read_proc(pid: u32) -> Option<Proc> {
    use std::os::unix::fs::MetadataExt;
    let dir = PathBuf::from(format!("/proc/{pid}"));
    let uid = std::fs::metadata(&dir).ok()?.uid();
    // A window outlives an upgrade that replaced its binary; the link
    // then reads `…/ply (deleted)`.
    let exe = std::fs::read_link(dir.join("exe"))
        .map(
            |p| match p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
                Some(s) => PathBuf::from(s),
                None => p,
            },
        )
        .unwrap_or_default();
    let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
    let args = cmdline
        .strip_suffix(&[0])
        .unwrap_or(&cmdline)
        .split(|b| *b == 0)
        .skip(1)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    Some(Proc { uid, exe, args })
}

#[cfg(target_os = "macos")]
fn read_proc(pid: u32) -> Option<Proc> {
    use std::os::unix::ffi::OsStrExt;
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: a zeroed plain C struct, filled by the kernel up to `size`.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if n != size {
        return None;
    }
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the kernel writes at most `buf.len()` bytes.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let exe = match usize::try_from(n) {
        Ok(n) if n > 0 => PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n])),
        _ => PathBuf::new(),
    };
    let args = procargs(pid).unwrap_or_default();
    Some(Proc {
        uid: info.pbi_uid,
        exe,
        args,
    })
}

/// A process's argv on macOS (`KERN_PROCARGS2`), after argv[0].
#[cfg(target_os = "macos")]
fn procargs(pid: libc::c_int) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: the first call only asks for the size.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: the kernel writes at most `size` bytes and updates it.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(size);
    parse_procargs2(&buf)
}

/// `KERN_PROCARGS2`'s layout: argc (a native int), the exec path, NUL
/// padding, then argc NUL-terminated arguments, then the environment.
#[cfg(any(target_os = "macos", test))]
fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let rest = &buf[4..];
    let rest = &rest[rest.iter().position(|b| *b == 0)?..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let argv: Vec<String> = rest
        .split(|b| *b == 0)
        .take(usize::try_from(argc).ok()?)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    Some(argv.into_iter().skip(1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn proc(uid: u32, exe: &str, args: &[&str]) -> Proc {
        Proc {
            uid,
            exe: PathBuf::from(exe),
            args: strings(args),
        }
    }

    #[test]
    fn only_a_ply_window_of_this_user_is_a_window() {
        let me = 501;
        let bin = "/Users/u/.local/bin/ply";
        for args in [
            &[][..],
            &["attach", "dev"],
            &["-f"],
            &["--foreground", "attach", "dev"],
            &["-psn_0_12345"],
        ] {
            assert_eq!(
                judge(Some(&proc(me, bin, args)), me),
                Verdict::Window,
                "{args:?}"
            );
        }
        assert_eq!(judge(None, me), Verdict::Gone);
        // The pid came back as something else.
        assert!(matches!(
            judge(Some(&proc(0, bin, &["attach", "dev"])), me),
            Verdict::Other(_)
        ));
        assert!(matches!(
            judge(Some(&proc(me, "/bin/zsh", &[])), me),
            Verdict::Other(_)
        ));
        assert!(matches!(
            judge(Some(&proc(me, "/opt/plyd", &[])), me),
            Verdict::Other(_)
        ));
        assert!(matches!(
            judge(Some(&proc(me, "", &[])), me),
            Verdict::Other(_)
        ));
        // ply, but not a window: `ply run --keep`'s wrapper holds a
        // command in a pane and would die of SIGUSR2.
        for args in [
            &["__keep", "--", "make"][..],
            &["window", "heal"],
            &["ls"],
            &["-f", "ls"],
        ] {
            assert!(
                matches!(judge(Some(&proc(me, bin, args)), me), Verdict::Other(_)),
                "{args:?}"
            );
        }
    }

    #[test]
    fn procargs2_is_parsed_past_the_exec_path_and_its_padding() {
        let mut buf = 3i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/Users/u/.local/bin/ply\0\0\0\0");
        buf.extend_from_slice(b"ply\0attach\0two words\0HOME=/Users/u\0");
        assert_eq!(
            parse_procargs2(&buf),
            Some(strings(&["attach", "two words"]))
        );
        let mut bare = 1i32.to_ne_bytes().to_vec();
        bare.extend_from_slice(b"/x/ply\0\0ply\0PATH=/bin\0");
        assert_eq!(parse_procargs2(&bare), Some(vec![]));
        assert_eq!(parse_procargs2(b"\x01\x00"), None);
    }

    /// Against real processes: this test binary is not a ply window; a
    /// copy of it named `ply` reads as ply, as this user, with its
    /// arguments, and is still not a window; an exited child is gone.
    /// (A copy of /bin/sleep won't do: macOS kills a copied system binary.)
    #[test]
    fn a_real_pid_is_read_and_judged() {
        let uid = unsafe { libc::getuid() };
        let me = read_proc(std::process::id()).expect("this process");
        assert_eq!(me.uid, uid);
        assert_eq!(me.exe, std::env::current_exe().unwrap());
        assert_eq!(me.args, std::env::args().skip(1).collect::<Vec<_>>());
        assert!(matches!(judge(Some(&me), uid), Verdict::Other(_)));

        let dir = PathBuf::from(format!("/tmp/p{:x}heal", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("ply");
        std::fs::copy(std::env::current_exe().unwrap(), &fake).unwrap();
        let args = ["heal::tests::a_child_that_waits", "--exact"];
        let mut child = std::process::Command::new(&fake)
            .args(args)
            .env("PLY_HEAL_CHILD", "1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let seen = read_proc(child.id());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        let seen = seen.expect("the child");
        assert_eq!(seen.uid, uid);
        assert_eq!(seen.exe.file_name().unwrap(), "ply");
        assert_eq!(seen.args, strings(&args));
        assert!(matches!(judge(Some(&seen), uid), Verdict::Other(_)));
        let as_window = Proc {
            args: strings(&["attach", "dev"]),
            ..seen
        };
        assert_eq!(judge(Some(&as_window), uid), Verdict::Window);

        let mut done = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let gone = done.id();
        done.wait().unwrap();
        assert_eq!(judge(read_proc(gone).as_ref(), uid), Verdict::Gone);
    }

    /// The process `a_real_pid_is_read_and_judged` looks at; returns at
    /// once in a normal run.
    #[test]
    fn a_child_that_waits() {
        if std::env::var_os("PLY_HEAL_CHILD").is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn session_names_are_printed_as_a_shell_reads_them() {
        assert_eq!(shell_word("dev"), "dev");
        assert_eq!(shell_word("default-2"), "default-2");
        assert_eq!(shell_word("two words"), "'two words'");
        assert_eq!(shell_word("it's"), r"'it'\''s'");
        assert_eq!(shell_word(""), "''");
    }

    /// A SIGUSR2 to the process posts one heal and does not end it (the
    /// default action would kill the test binary).
    #[test]
    fn sigusr2_posts_a_heal_instead_of_ending_the_window() {
        let (tx, rx) = std::sync::mpsc::channel();
        start(move || tx.send(()).is_ok()).unwrap();
        // SAFETY: a signal to ourselves, which `start` now catches.
        assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGUSR2) }, 0);
        rx.recv_timeout(Duration::from_secs(10))
            .expect("SIGUSR2 posted a heal");
    }
}
