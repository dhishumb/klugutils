//! External processes: `:spawn`, userscripts (qutebrowser's FIFO protocol) and the external
//! editor. Everything blocking runs on its own thread; results come back to the shell as
//! `UserEvent::Call` closures, so the main thread never waits on a process or a file.

use crate::shell::{Shell, call_on_main};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// How `:spawn` reports on a process.
#[derive(Clone, Copy, Default)]
pub struct Report {
    /// Messages when the process starts and exits.
    pub verbose: bool,
    /// Every stdout line as an info message, every stderr line as an error.
    pub output_messages: bool,
    /// Show stdout+stderr in a new tab when the process exits.
    pub output: bool,
}

/// Runs on the main thread when a process exits, with its exit code (None if killed).
pub type OnExit = Box<dyn FnOnce(&mut Shell, Option<i32>) + Send>;

/// Runs on the main thread each time the editor saved a new text.
pub type OnEdit = Arc<dyn Fn(&mut Shell, String) + Send + Sync>;

/// Runs on the main thread once the editor exited, told whether it exited cleanly.
pub type OnEditDone = Box<dyn FnOnce(&mut Shell, bool) + Send>;

pub struct Spec {
    pub what: &'static str,
    pub cmd: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub report: Report,
    /// Runs on the main thread after the process exits, with the exit code (None if killed).
    pub on_exit: Option<OnExit>,
}

pub fn expand_user(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        return format!("{}/{rest}", std::env::var("HOME").unwrap_or_default());
    }
    if path == "~" {
        return std::env::var("HOME").unwrap_or_default();
    }
    path.to_string()
}

/// Variables of Ermine's own that a process it starts for the user does not get: the
/// test knobs that carry a password (`ERMINE_TEST_AUTH=user:pass`). The rest of the
/// environment is passed on, as a shell does: a userscript or an editor needs `PATH`,
/// `HOME`, the locale and the display, and what else the user's session holds is theirs.
const SCRUBBED_ENV: &[&str] = &["ERMINE_TEST_AUTH"];

/// A process started for the user: without Ermine's test knobs (`SCRUBBED_ENV`), and with
/// the umask Ermine was started with instead of its own 077 (`private.rs`).
pub fn scrub_env(c: &mut Command) {
    for name in SCRUBBED_ENV {
        c.env_remove(name);
    }
    restore_umask(c);
}

/// The child starts with the umask Ermine was started with (a relaunched Ermine sets its
/// own 077 again and must learn the user's from it).
pub fn restore_umask(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    let mask = crate::private::user_umask();
    // SAFETY: umask is async-signal-safe and touches nothing but the child's own mask.
    unsafe {
        c.pre_exec(move || {
            libc::umask(mask);
            Ok(())
        });
    }
}

/// Start a process detached from Ermine (its own process group; keeps running after quit).
/// A thread reaps it: it is still Ermine's child, and one that exits first (`open`,
/// `xdg-open`, `:spawn -d`) would stay a zombie until Ermine quits.
pub fn start_detached(cmd: &str, args: &[String]) -> Result<u32, String> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(cmd);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    scrub_env(&mut c);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    std::thread::Builder::new()
        .name(format!("detached-{pid}"))
        .spawn(move || child.wait())
        .map_err(|e| e.to_string())?;
    Ok(pid)
}

/// Start `spec.cmd` and watch it from a thread. Fails synchronously only if the process
/// cannot be started.
pub fn start(spec: Spec) -> Result<u32, String> {
    let Spec {
        what,
        cmd,
        args,
        env,
        report,
        on_exit,
    } = spec;
    let mut c = Command::new(&cmd);
    c.args(&args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    scrub_env(&mut c);
    let mut child = c
        .spawn()
        .map_err(|e| format!("Error while spawning {what}: {e}"))?;
    let pid = child.id();
    // The program and the number of arguments: an argument may be a URL with its
    // query, the clipboard or a page's text (`{url}`, `{clipboard}`, hint targets).
    tracing::debug!(
        pid,
        args = args.len(),
        "executing {what}: {}",
        program_name(&cmd)
    );
    let cmdline = std::iter::once(cmd.clone())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    if report.verbose {
        let line = cmdline.clone();
        call_on_main(move |s| s.show_info(format!("Executing: {line}")));
    }
    // One thread per process: it reads both pipes to their ends and reaps the process.
    std::thread::Builder::new()
        .name(format!("{what}-{pid}"))
        .spawn(move || {
            let mut out = [String::new(), String::new()];
            let mut dropped = [false, false];
            let status = read_lines(&mut child, |is_err, line| {
                let i = usize::from(is_err);
                dropped[i] |= push_capped(&mut out[i], &line, OUTPUT_CAP);
                if report.output_messages {
                    call_on_main(move |s| {
                        if is_err {
                            s.show_error(line)
                        } else {
                            s.show_info(line)
                        }
                    });
                }
            });
            let [mut stdout, mut stderr] = out;
            for (buf, dropped) in [(&mut stdout, dropped[0]), (&mut stderr, dropped[1])] {
                if dropped {
                    buf.insert_str(0, OUTPUT_DROPPED);
                }
            }
            let code = status.ok().and_then(|s| s.code());
            tracing::debug!(pid, ?code, "{what} exited");
            call_on_main(move |s| {
                match code {
                    Some(0) => {
                        if report.verbose {
                            s.show_info(format!("{} exited successfully.", capitalize(what)));
                        }
                    }
                    Some(c) => {
                        s.show_error(format!("{} exited with status {c}.", capitalize(what)));
                        if !stderr.trim().is_empty() && !report.output_messages {
                            tracing::warn!(bytes = stderr.len(), "{what} wrote to stderr");
                        }
                    }
                    None => s.show_error(format!("{} was killed.", capitalize(what))),
                }
                if report.output {
                    s.show_output_page(&cmdline, &stdout, &stderr);
                }
                if let Some(f) = on_exit {
                    f(s, code);
                }
            });
        })
        .map_err(|e| e.to_string())?;
    Ok(pid)
}

/// Read a child's piped stdout and stderr to their ends on the calling thread (`poll` on
/// both), handing over each line (lossy UTF-8, without its line ending) and whether it came
/// from stderr, and reap the child. It is reaped as soon as it exits ([`exit_fd`] is polled
/// with the pipes), not when the pipes close: a child that leaves a background job holding
/// them (`cmd &`) would otherwise stay a zombie until that job exits.
fn read_lines(
    child: &mut std::process::Child,
    mut each: impl FnMut(bool, String),
) -> std::io::Result<std::process::ExitStatus> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, OwnedFd};
    let mut files = [
        std::fs::File::from(OwnedFd::from(child.stdout.take().expect("piped stdout"))),
        std::fs::File::from(OwnedFd::from(child.stderr.take().expect("piped stderr"))),
    ];
    let exited = exit_fd(child.id());
    // Without one (or when it exited before the kqueue saw it), reap it now if it is done.
    let mut status = if exited.is_none() {
        child.try_wait().ok().flatten()
    } else {
        None
    };
    let mut bufs = [Vec::new(), Vec::new()];
    let mut open = [true, true];
    let mut chunk = [0u8; 8192];
    let mut emit = |is_err: bool, mut line: Vec<u8>| {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        each(is_err, String::from_utf8_lossy(&line).into_owned());
    };
    while open.iter().any(|o| *o) {
        let which: Vec<usize> = (0..2).filter(|&i| open[i]).collect();
        let mut fds: Vec<libc::pollfd> = which
            .iter()
            .map(|&i| libc::pollfd {
                fd: files[i].as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let watch = exited.as_ref().filter(|_| status.is_none());
        if let Some(fd) = watch {
            fds.push(libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd structs for the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if watch.is_some() && fds[which.len()].revents != 0 {
            // It has exited: `wait` returns at once and the readable fd leaves the set.
            status = Some(child.wait()?);
        }
        for (&i, p) in which.iter().zip(&fds) {
            if p.revents == 0 {
                continue;
            }
            match files[i].read(&mut chunk) {
                Ok(0) => open[i] = false,
                Ok(k) => bufs[i].extend_from_slice(&chunk[..k]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => open[i] = false,
            }
            while let Some(end) = bufs[i].iter().position(|&b| b == b'\n') {
                let rest = bufs[i].split_off(end + 1);
                let mut line = std::mem::replace(&mut bufs[i], rest);
                line.pop();
                emit(i == 1, line);
            }
        }
    }
    for (i, buf) in bufs.into_iter().enumerate() {
        if !buf.is_empty() {
            emit(i == 1, buf);
        }
    }
    match status {
        Some(status) => Ok(status),
        None => child.wait(),
    }
}

/// A descriptor that turns readable when process `pid` (a child) exits: a pidfd on Linux, a
/// kqueue with a `NOTE_EXIT` filter on macOS. None where there is none (a kernel before
/// 5.3, a child that already exited).
fn exit_fd(pid: u32) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::{FromRawFd, OwnedFd};
    #[cfg(target_os = "linux")]
    {
        // SAFETY: pidfd_open takes a pid and flags and returns a new descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
        // SAFETY: a descriptor pidfd_open just returned, owned by nobody else.
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: kqueue has no preconditions.
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return None;
        }
        // SAFETY: a descriptor kqueue just returned, owned by nobody else.
        let kq = unsafe { OwnedFd::from_raw_fd(kq) };
        let change = libc::kevent {
            ident: pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one valid change, no event list, no timeout (registration only).
        let n = unsafe {
            libc::kevent(
                std::os::fd::AsRawFd::as_raw_fd(&kq),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        (n >= 0).then_some(kq)
    }
}

/// What a process prints is kept for `:spawn --output` while it runs, the last this many
/// bytes per stream: a process that prints without end must not grow Ermine without end.
const OUTPUT_CAP: usize = 4 << 20;
/// Put in front of output whose beginning was dropped.
const OUTPUT_DROPPED: &str = "[earlier output dropped: only the last 4 MiB is kept]\n";

/// Append `line` and a newline to `buf`, keeping at most about `cap` bytes, the newest:
/// once it is half again over, the oldest whole lines go. Whether anything went.
fn push_capped(buf: &mut String, line: &str, cap: usize) -> bool {
    buf.push_str(line);
    buf.push('\n');
    if buf.len() <= cap + cap / 2 {
        return false;
    }
    let mut cut = buf.len() - cap;
    while !buf.is_char_boundary(cut) {
        cut += 1;
    }
    // At a line start where there is one.
    if let Some(nl) = buf[cut..].find('\n') {
        cut += nl + 1;
    }
    buf.drain(..cut);
    true
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// --- userscripts ---------------------------------------------------------------------------

/// Where `:spawn --userscript name` looks for `name`: Ermine's own directory first, then
/// qutebrowser's, so an existing collection keeps working.
pub fn userscript_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut dirs = vec![crate::ermine_dir().join("userscripts")];
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(xdg).join("qutebrowser").join("userscripts"));
    } else {
        dirs.push(
            home.join(".local")
                .join("share")
                .join("qutebrowser")
                .join("userscripts"),
        );
    }
    dirs.push(PathBuf::from("/usr/share/qutebrowser/userscripts"));
    dirs
}

/// Resolve a userscript name or path (`~` expanded).
pub fn find_userscript(cmd: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(expand_user(cmd));
    if path.is_absolute() {
        if path.exists() {
            return Ok(path);
        }
        return Err(format!("Userscript '{}' not found", path.display()));
    }
    let dirs = userscript_dirs();
    for dir in &dirs {
        let candidate = dir.join(cmd);
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "Userscript '{cmd}' not found in userscript directories {}",
        dirs.iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// The file name of a program, for a log line (a path may name the user's files).
pub fn program_name(cmd: &str) -> &str {
    cmd.rsplit('/').next().unwrap_or(cmd)
}

/// An empty file only this user can read, in the runtime directory: where the external
/// file picker writes the chosen paths.
pub fn private_file(prefix: &str) -> Result<PathBuf, String> {
    let path = runtime_dir()?.join(unique_name(prefix));
    write_private(&path, "").map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
    Ok(path)
}

/// Directory (0700) for the userscript FIFOs, page dumps and editor files, like
/// qutebrowser's runtime dir. They hold page contents and form text, so they stay out of
/// a shared `/tmp`.
fn runtime_dir() -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::ermine_dir().join("runtime");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Error creating {}: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Ok(dir)
}

fn unique_name(prefix: &str) -> String {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{prefix}{}-{nanos}-{seq}", std::process::id())
}

/// Write a new file only this user can read (0600, never an existing file or a symlink).
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(contents.as_bytes())
}

/// Line that the exit watcher writes into the FIFO so the reader thread stops: the reader
/// holds the FIFO open read/write (as qutebrowser does) and would otherwise never see EOF.
const FIFO_SENTINEL: &str = "\u{0}ermine-userscript-done";

/// Run a userscript with qutebrowser's protocol: `QUTE_FIFO` is a named pipe the script
/// writes command lines to, `QUTE_HTML`/`QUTE_TEXT` are files with the page source and text,
/// plus the `QUTE_*` variables in `env`.
pub fn run_userscript(
    path: &Path,
    args: Vec<String>,
    mut env: Vec<(String, String)>,
    html: String,
    text: String,
    report: Report,
) -> Result<(), String> {
    let dir = runtime_dir()?;
    let fifo = dir.join(unique_name("userscript-"));
    let c_path = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path; mkfifo has no other preconditions.
    if unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } != 0 {
        return Err(format!(
            "Error while creating FIFO: {}",
            std::io::Error::last_os_error()
        ));
    }
    let html_file = dir.join(unique_name("userscript-html-"));
    let text_file = dir.join(unique_name("userscript-text-"));
    write_private(&html_file, &html).map_err(|e| format!("Error writing QUTE_HTML: {e}"))?;
    write_private(&text_file, &text).map_err(|e| format!("Error writing QUTE_TEXT: {e}"))?;
    env.push(("QUTE_FIFO".into(), fifo.to_string_lossy().into_owned()));
    env.push(("QUTE_HTML".into(), html_file.to_string_lossy().into_owned()));
    env.push(("QUTE_TEXT".into(), text_file.to_string_lossy().into_owned()));

    // Reader: lines from the FIFO are command lines for the shell.
    let fifo_reader = fifo.clone();
    let reader = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo_reader)
        .map_err(|e| format!("Error opening FIFO: {e}"))?;
    std::thread::Builder::new()
        .name("userscript-fifo".into())
        .spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if line == FIFO_SENTINEL {
                    break;
                }
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                tracing::debug!(
                    "got userscript command: {}",
                    line.split_whitespace().next().unwrap_or_default()
                );
                call_on_main(move |s| s.run_command_line(&line, None));
            }
        })
        .map_err(|e| e.to_string())?;

    let cleanup_fifo = fifo.clone();
    let on_exit: OnExit = Box::new(move |_s, _code| {
        // Stop the reader, then remove the pipe and the dump files.
        let fifo = cleanup_fifo;
        std::thread::spawn(move || {
            if let Ok(mut w) = std::fs::OpenOptions::new().write(true).open(&fifo) {
                let _ = writeln!(w, "{FIFO_SENTINEL}");
            }
            std::thread::sleep(Duration::from_millis(50));
            let _ = std::fs::remove_file(&fifo);
            let _ = std::fs::remove_file(&html_file);
            let _ = std::fs::remove_file(&text_file);
        });
    });
    start(Spec {
        what: "userscript",
        cmd: path.to_string_lossy().into_owned(),
        args,
        env,
        report,
        on_exit: Some(on_exit),
    })
    .map(|_| ())
    .inspect_err(|_| {
        let _ = std::fs::remove_file(&fifo);
    })
}

// --- external editor -----------------------------------------------------------------------

/// What the login shell knows that a Dock or desktop launch does not: `$VISUAL`, `$EDITOR`
/// and the `$PATH` the user's editors live on.
#[derive(Debug, Default)]
pub struct LoginEnv {
    pub visual: Option<String>,
    pub editor: Option<String>,
    pub path: Option<String>,
}

static LOGIN_ENV: std::sync::OnceLock<LoginEnv> = std::sync::OnceLock::new();

/// Started without `$VISUAL` and `$EDITOR` (from the Dock or a desktop entry): ask the login
/// shell for them and its `$PATH`, once, on a thread. The shell runs interactive (`-lic`,
/// where most people set them) in its own session, so it can never touch a terminal, and is
/// killed after 5 s. Until it answers, editor resolution uses Ermine's own environment.
pub fn read_login_env() {
    if std::env::var_os("VISUAL").is_some() || std::env::var_os("EDITOR").is_some() {
        let _ = LOGIN_ENV.set(LoginEnv::default());
        return;
    }
    let _ = std::thread::Builder::new()
        .name("login-env".into())
        .spawn(|| {
            let env = login_env().unwrap_or_else(|e| {
                tracing::debug!("login shell environment: {e}");
                LoginEnv::default()
            });
            tracing::debug!(
                visual = env.visual.is_some(),
                editor = env.editor.is_some(),
                path = env.path.is_some(),
                "login shell environment"
            );
            let _ = LOGIN_ENV.set(env);
        });
}

const LOGIN_ENV_MARK: &str = "__ermine_login_env__";

fn login_env() -> Result<LoginEnv, String> {
    use std::os::unix::process::CommandExt;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script =
        format!(r#"printf '\n{LOGIN_ENV_MARK}\n%s\n%s\n%s\n' "$VISUAL" "$EDITOR" "$PATH""#);
    let mut cmd = Command::new(&shell);
    cmd.args(["-lic", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe; it gives the shell no controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("{shell}: {e}"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{shell} -lic took over 5 s"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut stdout, &mut out);
    }
    Ok(parse_login_env(&out))
}

/// The three lines after the marker (rc files may print anything before it).
fn parse_login_env(out: &str) -> LoginEnv {
    let lines = out.rsplit_once(LOGIN_ENV_MARK).map_or("", |(_, rest)| rest);
    // Exactly one newline ends the marker line: an empty $VISUAL is an empty line.
    let mut lines = lines.strip_prefix('\n').unwrap_or(lines).split('\n');
    let mut next = || {
        lines
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    LoginEnv {
        visual: next(),
        editor: next(),
        path: next(),
    }
}

/// `$PATH` for finding and running editors: Ermine's own, then the login shell's.
pub fn editor_path() -> String {
    let own = std::env::var("PATH").unwrap_or_default();
    let login = LOGIN_ENV
        .get()
        .and_then(|e| e.path.clone())
        .unwrap_or_default();
    let mut dirs: Vec<&str> = vec![];
    for dir in own.split(':').chain(login.split(':')) {
        if !dir.is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.join(":")
}

/// The environment `ermine_core::editor::resolve` reads: Ermine's own variables, else the
/// login shell's.
pub fn editor_env() -> ermine_core::editor::EditorEnv {
    let login = LOGIN_ENV.get();
    let var = |name: &str, from_login: Option<&Option<String>>| {
        std::env::var(name)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| from_login.cloned().flatten())
    };
    // Ply's panes say TERM_PROGRAM=ghostty (for the image tools) and PLY=1.
    let term_program = if std::env::var_os("PLY").is_some_and(|v| v == "1") {
        Some("ply".to_string())
    } else {
        std::env::var("TERM_PROGRAM").ok()
    };
    ermine_core::editor::EditorEnv {
        visual: var("VISUAL", login.map(|l| &l.visual)),
        editor: var("EDITOR", login.map(|l| &l.editor)),
        term_program,
        macos: cfg!(target_os = "macos"),
        ..Default::default()
    }
}

/// How long one lookup program (`ply ls --json`, `xdg-mime`) may take before it is killed
/// and its answer counted as unknown.
const LOOKUP_LIMIT: Duration = Duration::from_secs(2);

/// Resolve the editor (Linux, `editor.command` at its default) with what other programs
/// know: the Ply session for a terminal editor ([`ply_session`]) and, when the answer is
/// the last resort `xdg-open`, whether it would open a window ([`xdg_open_problem`]).
/// Runs those programs, each bounded by [`LOOKUP_LIMIT`]: call it off the main thread.
pub fn resolve_editor_with_lookups(
    configured: &[String],
    mut env: ermine_core::editor::EditorEnv,
    file: Option<&Path>,
) -> Result<Vec<String>, String> {
    use ermine_core::editor::{is_xdg_open, resolve};
    env.ply_session = ply_session();
    let resolved = resolve(configured, &env, &which);
    if let Ok(argv) = &resolved
        && is_xdg_open(argv)
    {
        env.xdg_open_unusable = xdg_open_problem(file);
        let resolved = resolve(configured, &env, &which);
        tracing::debug!(?env, ?resolved, "editor");
        return resolved;
    }
    tracing::debug!(?env, ?resolved, "editor");
    resolved
}

/// The live Ply session an editor tab opens in (`ermine_core::editor::ply_session` of
/// `ply ls --json`), only from a plyd that already runs: `ply ls` would start one (and
/// with it the saved sessions' shells) when none does.
fn ply_session() -> Option<String> {
    let ply = which("ply")?;
    let socket = klug_paths::socket_path(klug_paths::Product::Ply)?;
    std::os::unix::net::UnixStream::connect(&socket).ok()?;
    let out = output_within(&ply, &["ls", "--json"], LOOKUP_LIMIT)?;
    let session = ermine_core::editor::ply_session(&serde_json::from_str(&out).ok()?);
    tracing::debug!(found = session.is_some(), "ply session for the editor");
    session
}

/// Why `xdg-open FILE` would open no window, as `xdg-open`'s generic path finds the
/// handler: `xdg-mime query filetype` (text/plain without a file), then `xdg-mime query
/// default`, then that desktop entry in the XDG data directories
/// (`ermine_core::editor::desktop_entry_problem`). None when it would open one or when
/// something could not be learnt: xdg-open is then tried, and its exit status shown.
fn xdg_open_problem(file: Option<&Path>) -> Option<String> {
    let xdg_mime = which("xdg-mime")?;
    let first = |out: String| {
        let line = out.lines().next().unwrap_or("");
        line.split(';').next().unwrap_or("").trim().to_string()
    };
    let mime = file
        .and_then(|f| {
            output_within(
                &xdg_mime,
                &["query", "filetype", &f.to_string_lossy()],
                LOOKUP_LIMIT,
            )
        })
        .map(first)
        .filter(|m| m.contains('/'))
        .unwrap_or_else(|| "text/plain".into());
    let desktop = first(output_within(
        &xdg_mime,
        &["query", "default", &mime],
        LOOKUP_LIMIT,
    )?);
    if desktop.is_empty() {
        return Some(format!("no default application for {mime}"));
    }
    let text = desktop_entry(&desktop)?;
    let problem = ermine_core::editor::desktop_entry_problem(&text)?;
    // Debian's xdg-open runs a terminal entry in `$TERMINAL` or `x-terminal-emulator`
    // (xdg-utils 1.1.3-4.1, read 2026-12-19); with either installed it may open a window.
    let terminal_for_it = std::env::var("TERMINAL")
        .ok()
        .and_then(|t| t.split_whitespace().next().map(String::from))
        .and_then(|t| which(&t))
        .or_else(|| which("x-terminal-emulator"));
    if problem == "runs in a terminal" && terminal_for_it.is_some() {
        return None;
    }
    Some(format!(
        "the default application for {mime}, {desktop}, {problem}"
    ))
}

/// The text of desktop entry `id` (`vim.desktop`) from `$XDG_DATA_HOME/applications`
/// and each `$XDG_DATA_DIRS/applications`, the first found.
fn desktop_entry(id: &str) -> Option<String> {
    if id.contains('/') {
        return None;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| format!("{home}/.local/share"));
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(data_home.as_str())
        .chain(data_dirs.split(':'))
        .filter(|d| !d.is_empty())
        .find_map(|d| std::fs::read_to_string(Path::new(d).join("applications").join(id)).ok())
}

/// `program args`' stdout when it exits 0 within `limit` (at most 4 MiB of it); None when
/// it cannot start, fails, or takes longer (then it is killed). Blocks: call it off the
/// main thread.
fn output_within(program: &str, args: &[&str], limit: Duration) -> Option<String> {
    use std::io::Read;
    let mut c = Command::new(program);
    c.args(args)
        .env("PATH", editor_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    scrub_env(&mut c);
    let mut child = c.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Read while it runs, so a big answer never fills the pipe and stalls it.
    std::thread::Builder::new()
        .name("lookup-output".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.take(4 << 20).read_to_end(&mut buf);
            let _ = tx.send(buf);
        })
        .ok()?;
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                tracing::debug!("{} took over {limit:?}", program_name(program));
                return None;
            }
        }
    };
    let out = rx
        .recv_timeout(
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .max(Duration::from_millis(200)),
        )
        .ok()?;
    status
        .success()
        .then(|| String::from_utf8_lossy(&out).into_owned())
}

/// `which`: the full path of an executable on `editor_path()`; a path (with `/`, `~`
/// expanded) is returned as is when it exists.
pub fn which(name: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let name = expand_user(name);
    if name.contains('/') {
        return Path::new(&name).exists().then_some(name);
    }
    editor_path().split(':').find_map(|dir| {
        let candidate = Path::new(dir).join(&name);
        let meta = std::fs::metadata(&candidate).ok()?;
        (meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .then(|| candidate.to_string_lossy().into_owned())
    })
}

/// A launcher that returns at once (`open` without `-W`, `xdg-open`, a terminal that forks)
/// ends the editor process before the user has typed anything. When it exits cleanly within
/// this time, the watcher keeps polling the file instead...
const QUICK_EXIT: Duration = Duration::from_secs(2);
/// ...until it has not changed for this long.
const DETACHED_IDLE: Duration = Duration::from_secs(30 * 60);
/// An editor in a terminal that returns at once (`ply run`, `ermine_core::editor::DONE`)
/// reports its exit; the watcher waits for that at most this long (the one-day rule).
const DONE_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Open `file` in `editor.command` and report its contents whenever it changes (saved while
/// the editor runs, or at exit). `on_update` runs on the main thread each time; `on_done`
/// after the editor exits, with whether it exited cleanly.
pub fn edit_file(
    command: Vec<String>,
    file: PathBuf,
    caret: Option<usize>,
    initial_text: &str,
    remove_file: bool,
    on_update: OnEdit,
    on_done: Option<OnEditDone>,
) -> Result<(), String> {
    let (line, column) = line_column(initial_text, caret.unwrap_or(0));
    let Some((cmd, args)) = command.split_first() else {
        return Err("editor.command is empty".into());
    };
    let mut args = ermine_core::editor::fill(args, &file.to_string_lossy(), line, column);
    // A terminal that returns at once: the editor's exit status comes in this file.
    let done = match args.iter().position(|a| a == ermine_core::editor::DONE) {
        Some(i) => {
            let path = runtime_dir()?.join(unique_name("editor-done-"));
            args[i] = path.to_string_lossy().into_owned();
            Some(path)
        }
        None => None,
    };
    let cmd = expand_user(cmd);
    let started = std::time::Instant::now();
    let mut c = Command::new(&cmd);
    c.args(&args)
        .env("PATH", editor_path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    scrub_env(&mut c);
    let mut child = c
        .spawn()
        .map_err(|e| format!("Error while spawning editor: {e}"))?;
    tracing::debug!(
        pid = child.id(),
        args = args.len(),
        "editor: {}",
        program_name(&cmd)
    );
    let stderr = child.stderr.take();
    std::thread::Builder::new()
        .name("editor".into())
        .spawn(move || {
            let mut last_mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            let mut last_text: Option<String> = None;
            let report = |last_text: &mut Option<String>| match std::fs::read_to_string(&file) {
                Ok(text) => {
                    if last_text.as_deref() != Some(text.as_str()) {
                        *last_text = Some(text.clone());
                        let cb = on_update.clone();
                        call_on_main(move |s| cb(s, text));
                    }
                }
                Err(e) => {
                    let msg = format!("Failed to read back edited file: {e}");
                    call_on_main(move |s| s.show_error(msg));
                }
            };
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {}
                    Err(_) => break None,
                }
                std::thread::sleep(Duration::from_millis(250));
                let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                if mtime.is_some() && mtime != last_mtime {
                    last_mtime = mtime;
                    report(&mut last_text);
                }
            };
            let mut ok = matches!(status, Some(s) if s.success());
            // The launcher's own failure (`ply run` refused) is reported below as the
            // editor's; past it the editor's status comes in the done file.
            let mut code = status.and_then(|s| s.code());
            if let Some(done) = done.as_ref().filter(|_| ok) {
                tracing::debug!("editor runs in a terminal tab; waiting for its exit");
                let since = std::time::Instant::now();
                let written = loop {
                    std::thread::sleep(Duration::from_millis(250));
                    // Written in one `echo`, complete once it ends with its newline; read
                    // before the file's mtime, so a save just before the exit is seen.
                    let exited = std::fs::read_to_string(done)
                        .ok()
                        .filter(|s| s.ends_with('\n'));
                    let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                    if mtime.is_some() && mtime != last_mtime {
                        last_mtime = mtime;
                        report(&mut last_text);
                    }
                    if let Some(s) = exited {
                        break s.trim().parse::<i32>().ok();
                    }
                    if since.elapsed() > DONE_LIMIT {
                        tracing::debug!("editor did not report an exit within a day");
                        break Some(0);
                    }
                };
                let _ = std::fs::remove_file(done);
                code = written;
                ok = written == Some(0);
            } else if ok && started.elapsed() < QUICK_EXIT {
                tracing::debug!(
                    "editor returned at once; watching {} until {} min without a change",
                    file.display(),
                    DETACHED_IDLE.as_secs() / 60
                );
                let mut idle_since = std::time::Instant::now();
                while idle_since.elapsed() < DETACHED_IDLE {
                    std::thread::sleep(Duration::from_millis(250));
                    let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                    if mtime.is_some() && mtime != last_mtime {
                        last_mtime = mtime;
                        idle_since = std::time::Instant::now();
                        report(&mut last_text);
                    }
                }
            }
            if ok {
                report(&mut last_text);
            } else {
                let detail = stderr
                    .map(|mut e| {
                        let mut buf = String::new();
                        let _ = std::io::Read::read_to_string(&mut e, &mut buf);
                        buf
                    })
                    .unwrap_or_default();
                let msg = match code {
                    Some(c) => format!("Editor did quit abnormally (status {c})!"),
                    None => "Editor was killed!".to_string(),
                };
                if !detail.trim().is_empty() {
                    tracing::warn!(bytes = detail.len(), "editor wrote to stderr");
                }
                call_on_main(move |s| s.show_error(msg));
            }
            if remove_file {
                let _ = std::fs::remove_file(&file);
            }
            if let Some(done) = on_done {
                call_on_main(move |s| done(s, ok));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Write `text` to a temporary file and edit it (`edit-text`, `edit-url`).
pub fn edit_text(
    command: Vec<String>,
    text: &str,
    caret: Option<usize>,
    remove_file: bool,
    on_update: OnEdit,
    on_done: Option<OnEditDone>,
) -> Result<(), String> {
    // In the 0700 runtime directory: an editor that saves through a new file and a
    // rename gives that file the default mode, which the directory then keeps private.
    let file = runtime_dir()?.join(format!("{}.txt", unique_name("editor-")));
    write_private(&file, text).map_err(|e| format!("Failed to create initial file: {e}"))?;
    edit_file(command, file, caret, text, remove_file, on_update, on_done)
}

/// 1-based line and column of a character offset (qutebrowser's `_calc_line_and_column`).
fn line_column(text: &str, caret: usize) -> (usize, usize) {
    let caret = caret.min(text.chars().count());
    let before: String = text.chars().take(caret).collect();
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both pipes on one thread: every line, in order per stream, the last one without a
    /// newline too, CR LF endings stripped, bad UTF-8 replaced.
    #[test]
    fn read_lines_both_pipes() {
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                r"printf 'a\nb\r\n'; printf 'e1\n' >&2; printf 'c\377'; printf 'e2' >&2",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut got = (Vec::new(), Vec::new());
        let status = read_lines(&mut child, |is_err, line| {
            if is_err {
                got.1.push(line)
            } else {
                got.0.push(line)
            }
        });
        assert!(status.unwrap().success());
        assert_eq!(got.0, ["a", "b", "c\u{fffd}"]);
        assert_eq!(got.1, ["e1", "e2"]);
    }

    /// Whether `pid` is gone, reaped (a zombie still exists for `kill`), within `limit`.
    fn reaped_within(pid: u32, limit: Duration) -> bool {
        let started = std::time::Instant::now();
        while started.elapsed() < limit {
            // SAFETY: signal 0 only checks that the process exists.
            if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// A child that exits while a background job still holds its pipes is reaped at once,
    /// not when the job exits (until 1.18.1 it stayed a zombie that long).
    #[test]
    fn read_lines_reaps_before_the_pipes_close() {
        // Reading from the start, and from after it exited (a zombie when the watch begins).
        let readers: Vec<_> = [Duration::ZERO, Duration::from_millis(300)]
            .into_iter()
            .map(|delay| {
                let mut child = Command::new("/bin/sh")
                    .args(["-c", "sleep 3 & echo started"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                let pid = child.id();
                std::thread::sleep(delay);
                let reader = std::thread::spawn(move || read_lines(&mut child, |_, _| {}));
                assert!(reaped_within(pid, Duration::from_secs(2)), "sh is a zombie");
                assert!(!reader.is_finished(), "sleep still holds the pipes");
                reader
            })
            .collect();
        for reader in readers {
            assert!(reader.join().unwrap().unwrap().success());
        }
    }

    /// A detached process is reaped when it exits, not left a zombie until Ermine quits.
    #[test]
    fn detached_process_is_reaped() {
        let pid = start_detached("/bin/sh", &["-c".into(), "exit 0".into()]).unwrap();
        assert!(reaped_within(pid, Duration::from_secs(2)), "sh is a zombie");
        assert!(start_detached("/nonexistent/ermine-test", &[]).is_err());
    }

    /// The output kept for `:spawn --output` stays under its cap however much is printed,
    /// with the newest lines; under the cap nothing is dropped.
    #[test]
    fn output_is_ring_capped() {
        let mut buf = String::new();
        let mut dropped = false;
        for i in 0..100_000 {
            dropped |= push_capped(&mut buf, &format!("line {i}"), 1000);
        }
        assert!(dropped);
        assert!(buf.len() <= 1500, "{}", buf.len());
        assert!(buf.ends_with("line 99999\n"));
        assert!(buf.starts_with("line "), "cut mid-line: {:?}", &buf[..20]);
        let mut small = String::new();
        assert!(!push_capped(&mut small, "a", 1000));
        assert!(!push_capped(&mut small, "ü", 1000));
        assert_eq!(small, "a\nü\n");
        // Multi-byte text is cut at a character boundary.
        let mut wide = String::new();
        for _ in 0..1000 {
            push_capped(&mut wide, "ééééééé", 100);
        }
        assert!(wide.len() <= 150);
    }

    #[test]
    fn line_and_column() {
        assert_eq!(line_column("", 0), (1, 1));
        assert_eq!(line_column("abc", 2), (1, 3));
        assert_eq!(line_column("ab\ncd\nef", 4), (2, 2));
        assert_eq!(line_column("ab\n", 3), (2, 1));
        assert_eq!(line_column("ab", 10), (1, 3));
    }

    #[test]
    fn login_env_after_marker() {
        let out = format!("motd junk\n\n{LOGIN_ENV_MARK}\nzed\nnvim\n/opt/homebrew/bin:/usr/bin\n");
        let env = parse_login_env(&out);
        assert_eq!(env.visual.as_deref(), Some("zed"));
        assert_eq!(env.editor.as_deref(), Some("nvim"));
        assert_eq!(env.path.as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
        let env = parse_login_env(&format!("\n{LOGIN_ENV_MARK}\n\nnvim\n/bin\n"));
        assert_eq!(env.visual, None);
        assert_eq!(env.editor.as_deref(), Some("nvim"));
        assert!(parse_login_env("no marker").editor.is_none());
    }

    #[test]
    fn private_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(unique_name("ermine-private-test-"));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("dump");
        write_private(&file, "page text").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "page text");
        // Never an existing file, and never through a planted symlink.
        assert!(write_private(&file, "again").is_err());
        let link = dir.join("link");
        std::os::unix::fs::symlink(dir.join("target"), &link).unwrap();
        assert!(write_private(&link, "x").is_err());
        assert!(!dir.join("target").exists());
        assert_ne!(unique_name("a-"), unique_name("a-"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn user_expansion() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_user("~/x"), format!("{home}/x"));
        assert_eq!(expand_user("/abs"), "/abs");
    }
}
