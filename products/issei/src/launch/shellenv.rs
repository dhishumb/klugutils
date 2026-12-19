//! The user's login shell's environment, under which an app starts.
//!
//! An app typed at the user's zsh sees what `.zshenv`, `.zprofile` and
//! `.zshrc` export (a corporate CA bundle, the proxy, `NO_PROXY`, a
//! PATH). Issei inherits whatever started *it*: a terminal's shell, or
//! a launcher's daemon (Pluck is a launchd agent; Ply panes get plyd's
//! environment), which has none of that. So a launch reads the login +
//! interactive shell's environment once (`$SHELL -l -i -c '… env -0'`)
//! and starts every app with it as the base; the app's own values (the
//! store's, its command's `KEY=value`, the venv, the *launch PATH*
//! setting) go over it (`plan::build_app`).
//!
//! It is read whole, not by a list of names, so a variable nobody
//! thought of still arrives. It never hangs or breaks a launch: the
//! shell runs in its own session (no terminal to grab), stdin
//! `/dev/null`, stderr dropped, output before a marker ignored (rc
//! files that print), at most [`TIMEOUT`], then its whole group is
//! killed. A shell that fails, hangs or prints no environment leaves
//! the launch with issei's own environment and one line saying so.
//!
//! Kept in memory only (it holds the user's secrets: never written,
//! never logged, no value in any message), per process, and read again
//! when a startup file changes ([`fingerprint`]), or after a day no
//! launch used it ([`sweep`]: released, read again on the next one). `ISSEI_LOGIN_SHELL`
//! names the shell (over `$SHELL`); set empty it turns the read off, as
//! `.cargo/config.toml` does for every test; the *shell env* setting
//! turns it off too.

use std::{
    collections::BTreeMap,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

/// How long the shell may take before the launch goes on without it.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// How long a CLI launch waits for the read: [`TIMEOUT`] and the
/// moment it takes to give the shell up, so a shell that hangs is
/// reported as such (once) rather than as a read still going.
pub const WAIT: Duration = Duration::from_secs(7);

/// Over `$SHELL`; empty = do not read the shell's environment.
pub const SHELL_VAR: &str = "ISSEI_LOGIN_SHELL";

/// Set (to `1`) in the shell issei reads, so a startup file can skip
/// what only a terminal wants (`[[ -n $ISSEI_SHELL_ENV ]] && return`).
pub const MARK_VAR: &str = "ISSEI_SHELL_ENV";

const BEGIN: &str = "__ISSEI_SHELL_ENV_BEGIN__";
const END: &str = "__ISSEI_SHELL_ENV_END__";
/// More than any real environment; a shell printing without end is cut.
const MAX_OUTPUT: usize = 4 << 20;

/// Keys a shell sets for itself, never the user's: not passed on.
const VOLATILE: [&str; 5] = ["_", "SHLVL", "PWD", "OLDPWD", MARK_VAR];

/// What the shell's environment adds to issei's own for an app: set
/// first, under every value of the app's own (`plan::build_app`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    /// The shell's pairs issei's own environment lacks or has otherwise.
    pub set: Vec<(String, String)>,
    /// Keys issei's own environment has and the shell's startup files
    /// took out.
    pub unset: Vec<String>,
    /// `zsh -l -i`, when the layer came from a shell.
    pub shell: Option<String>,
}

impl Layer {
    /// The shell's PATH, when it differs from issei's own.
    pub fn path(&self) -> Option<&str> {
        self.set
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_str())
    }
}

/// The base a launch builds its apps' environments on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Base {
    pub layer: Layer,
    /// One line for pre-flight (`Info`): where the base came from, or
    /// why it is issei's own. Counts and names of shells only.
    pub note: Option<String>,
}

/// The shell to read: `ISSEI_LOGIN_SHELL`, else `$SHELL`, else the
/// account's. `None` = turned off (`ISSEI_LOGIN_SHELL` empty).
pub fn shell() -> Option<PathBuf> {
    if let Some(v) = std::env::var_os(SHELL_VAR) {
        return (!v.is_empty()).then(|| PathBuf::from(v));
    }
    if let Some(v) = std::env::var_os("SHELL").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(v));
    }
    nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|u| u.shell)
        .filter(|s| !s.as_os_str().is_empty())
}

/// The script given to `-c`: a marker, the environment NUL-separated,
/// a marker. Plain enough for zsh, bash, sh, ksh and fish.
fn script() -> String {
    format!("printf '\\n{BEGIN}\\n'; command env -0; printf '{END}\\n'")
}

/// The pairs between the markers of `out`: whatever a startup file
/// printed before is skipped. `None` when the markers are not both there
/// (the shell died, or the `-c` never ran).
pub fn parse(out: &[u8]) -> Option<Vec<(String, String)>> {
    let begin = format!("\n{BEGIN}\n");
    let start = find(out, begin.as_bytes())? + begin.len();
    let rest = &out[start..];
    let end_mark = format!("\0{END}");
    let end = find(rest, end_mark.as_bytes())?;
    let body = &rest[..end];
    let mut pairs = Vec::new();
    for entry in body.split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((k, v)) = entry.split_once('=') else {
            continue;
        };
        if k.is_empty() || VOLATILE.contains(&k) {
            continue;
        }
        pairs.push((k.to_string(), v.to_string()));
    }
    (!pairs.is_empty()).then_some(pairs)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Run `shell -l -i -c <script>` and read its environment, within
/// `timeout`. The error is a short reason with no value in it.
pub fn capture(shell: &Path, timeout: Duration) -> Result<Vec<(String, String)>, String> {
    let name = display(shell);
    let mut cmd = Command::new(shell);
    cmd.args(["-l", "-i", "-c", &script()])
        .env(MARK_VAR, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(home) = std::env::var_os("HOME") {
        cmd.current_dir(home);
    }
    // SAFETY: setsid is async-signal-safe and touches no shared state.
    // Its own session: no controlling terminal, so an interactive
    // shell cannot touch the terminal issei's TUI holds, and the whole
    // group can be killed.
    unsafe {
        cmd.pre_exec(|| {
            nix::unistd::setsid().map_err(std::io::Error::other)?;
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{name} did not start: {e}"))?;
    let pid = child.id();
    let kill_group = || {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGKILL,
        );
    };
    let mut out = child.stdout.take().expect("piped");
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name("issei-shell-env".into())
        .spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match out.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if buf.len() < MAX_OUTPUT {
                            buf.extend_from_slice(&chunk[..n]);
                        }
                    }
                }
            }
            let _ = tx.send(buf);
        })
        .map_err(|e| format!("no thread for {name}: {e}"))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    // Whatever the startup files left behind in the group goes too, so
    // nothing holds the pipe and nothing outlives the read.
    kill_group();
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "{name} -l -i took over {} s",
            timeout.as_secs_f32().round()
        ));
    };
    let buf = rx
        .recv_timeout(Duration::from_millis(500))
        .map_err(|_| format!("{name} -l -i left its output open"))?;
    match parse(&buf) {
        Some(p) => Ok(p),
        None if !status.success() => Err(format!(
            "{name} -l -i exited with {} before printing its environment",
            status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "a signal".into())
        )),
        None => Err(format!(
            "{name} -l -i printed no environment issei could read"
        )),
    }
}

fn display(shell: &Path) -> String {
    shell
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| shell.display().to_string())
}

/// The startup files a login + interactive shell reads (zsh, bash,
/// sh), with their size and times: a change to any is a new read. A
/// file one of them sources is not watched.
pub fn fingerprint(shell: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let zdot = std::env::var_os("ZDOTDIR")
        .map(PathBuf::from)
        .or(home.clone());
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(z) = &zdot {
        for f in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
            files.push(z.join(f));
        }
    }
    if let Some(h) = &home {
        for f in [".bash_profile", ".bash_login", ".profile", ".bashrc"] {
            files.push(h.join(f));
        }
    }
    for f in [
        "/etc/zshenv",
        "/etc/zprofile",
        "/etc/zshrc",
        "/etc/zlogin",
        "/etc/zsh/zshenv",
        "/etc/zsh/zprofile",
        "/etc/zsh/zshrc",
        "/etc/zsh/zlogin",
        "/etc/profile",
        "/etc/bashrc",
        "/etc/bash.bashrc",
    ] {
        files.push(PathBuf::from(f));
    }
    let mut s = shell.display().to_string();
    for f in files {
        let stamp = std::fs::metadata(&f).ok().map(|m| {
            let t = |r: std::io::Result<SystemTime>| {
                r.ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            };
            use std::os::unix::fs::MetadataExt;
            (m.len(), t(m.modified()), m.ino(), m.ctime())
        });
        s.push_str(&format!("|{}:{stamp:?}", f.display()));
    }
    s
}

#[derive(Clone)]
enum State {
    Reading,
    Done(Result<Arc<Vec<(String, String)>>, String>),
}

struct Entry {
    print: String,
    state: State,
    /// The failure was said once (this process, this fingerprint).
    said: bool,
    /// The last launch that took it.
    used: crate::sweep::Stamp,
}

/// Release the environment read when no launch took it for
/// [`crate::sweep::MAX_IDLE`]; the next launch reads the shell again.
/// A read in progress is left alone. Nothing about it is logged (it
/// holds the user's values).
pub fn sweep(now: Instant) -> bool {
    let (lock, _) = cache();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    release_idle(&mut g, now)
}

fn release_idle(slot: &mut Option<Entry>, now: Instant) -> bool {
    let idle = slot
        .as_ref()
        .is_some_and(|e| matches!(e.state, State::Done(_)) && e.used.stale(now));
    if idle {
        *slot = None;
    }
    idle
}

fn cache() -> &'static (Mutex<Option<Entry>>, Condvar) {
    static C: OnceLock<(Mutex<Option<Entry>>, Condvar)> = OnceLock::new();
    C.get_or_init(|| (Mutex::new(None), Condvar::new()))
}

/// Start reading the shell's environment on a thread when this process
/// has no read for the current startup files yet; returns at once. The
/// TUI calls it at start, so its first launch does not wait.
pub fn prefetch() {
    if let Some(sh) = shell() {
        let _ = start(&sh);
    }
}

/// The fingerprint the read is for, a read started when there was none.
fn start(shell: &Path) -> String {
    let print = fingerprint(shell);
    let (lock, cv) = cache();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|e| e.print == print) {
        return print;
    }
    *g = Some(Entry {
        print: print.clone(),
        state: State::Reading,
        said: false,
        used: crate::sweep::Stamp::new(Instant::now()),
    });
    drop(g);
    let (sh, p) = (shell.to_path_buf(), print.clone());
    let spawned = std::thread::Builder::new()
        .name("issei-shell-env-read".into())
        .spawn(move || {
            let r = capture(&sh, TIMEOUT).map(Arc::new);
            if let Err(e) = &r {
                tracing::warn!("shell env: {e}; apps start with issei's own environment");
            }
            let (lock, cv) = cache();
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = g.as_mut().filter(|e| e.print == p) {
                e.state = State::Done(r);
            }
            cv.notify_all();
        });
    if spawned.is_err() {
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.as_mut() {
            e.state = State::Done(Err("no thread to read the shell".into()));
        }
        cv.notify_all();
    }
    print
}

/// The base for a launch: the shell's environment over issei's own
/// (`on` = the *shell env* setting), waiting at most `wait` for a read
/// in progress (the CLI waits the whole [`TIMEOUT`]; the TUI, which
/// read at start, does not wait).
pub fn base(on: bool, wait: Duration) -> Base {
    if !on {
        return Base::default();
    }
    let Some(sh) = shell() else {
        return Base::default();
    };
    let name = display(&sh);
    let print = start(&sh);
    let (lock, cv) = cache();
    let deadline = Instant::now() + wait;
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let Some(e) = g.as_mut().filter(|e| e.print == print) else {
            return Base::default();
        };
        e.used.touch(Instant::now());
        match e.state.clone() {
            State::Done(Ok(vars)) => {
                let layer = layer(&vars, std::env::vars_os(), &name);
                let note = Some(format!(
                    "env: base from your login shell ({name} -l -i): {} set, {} unset over issei's own; the app's values on top (issei env diff <slug> lists them)",
                    layer.set.len(),
                    layer.unset.len()
                ));
                return Base { layer, note };
            }
            State::Done(Err(why)) => {
                let note = (!e.said).then(|| {
                    format!(
                        "env: your login shell's environment was not read ({why}); apps start with issei's own (said once; fix the startup file, or settings set shell-env false)"
                    )
                });
                e.said = true;
                return Base {
                    layer: Layer::default(),
                    note,
                };
            }
            State::Reading => {
                let now = Instant::now();
                if now >= deadline {
                    return Base {
                        layer: Layer::default(),
                        note: Some(format!(
                            "env: your login shell ({name}) is still being read; this launch has issei's own environment"
                        )),
                    };
                }
                g = cv
                    .wait_timeout(g, deadline - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
    }
}

/// What `shell` adds to `ours`: its pairs ours lacks or has otherwise,
/// and the keys ours has that it took out (the shell was started with
/// ours, so a key missing from it was unset by a startup file).
pub fn layer(
    shell: &[(String, String)],
    ours: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    name: &str,
) -> Layer {
    let ours: BTreeMap<String, String> = ours
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    let theirs: BTreeMap<&str, &str> = shell
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let set = shell
        .iter()
        .filter(|(k, v)| !VOLATILE.contains(&k.as_str()) && ours.get(k) != Some(v))
        .cloned()
        .collect();
    let unset = ours
        .keys()
        .filter(|k| !VOLATILE.contains(&k.as_str()) && !theirs.contains_key(k.as_str()))
        .cloned()
        .collect();
    Layer {
        set,
        unset,
        shell: Some(format!("{name} -l -i")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_unused_for_a_day_is_released_and_a_used_one_stays() {
        let h = Duration::from_secs(3600);
        let t0 = Instant::now();
        let read = |state| {
            Some(Entry {
                print: "p".into(),
                state,
                said: false,
                used: crate::sweep::Stamp::new(t0),
            })
        };
        let vars = Arc::new(vec![("A".to_string(), "1".to_string())]);
        let mut slot = read(State::Done(Ok(vars.clone())));
        assert!(!release_idle(&mut slot, t0 + 23 * h));
        assert!(slot.is_some(), "used within the day: kept");
        slot.as_mut().unwrap().used.touch(t0 + 20 * h);
        assert!(!release_idle(&mut slot, t0 + 30 * h), "a launch at 20 h");
        assert!(release_idle(&mut slot, t0 + 45 * h));
        assert!(slot.is_none(), "released: the next launch reads again");
        // A failure is released the same way (said again after a re-read).
        let mut slot = read(State::Done(Err("x".into())));
        assert!(release_idle(&mut slot, t0 + 25 * h));
        // A read still going is never dropped under its waiter.
        let mut slot = read(State::Reading);
        assert!(!release_idle(&mut slot, t0 + 48 * h));
        assert!(slot.is_some());
    }

    fn os(pairs: &[(&str, &str)]) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn parse_skips_noise_and_volatile_keys() {
        let mut out = b"zoxide: detected a possible configuration issue\n".to_vec();
        out.extend_from_slice(format!("\n{BEGIN}\n").as_bytes());
        out.extend_from_slice(b"A=1\0MULTI=x\ny\0SHLVL=2\0_=/usr/bin/env\0PWD=/\0EQ=a=b\0");
        out.extend_from_slice(format!("{END}\nlogout noise\n").as_bytes());
        let p = parse(&out).unwrap();
        assert_eq!(
            p,
            vec![
                ("A".to_string(), "1".to_string()),
                ("MULTI".to_string(), "x\ny".to_string()),
                ("EQ".to_string(), "a=b".to_string()),
            ]
        );
    }

    #[test]
    fn parse_wants_both_markers() {
        assert_eq!(parse(b"garbage only"), None);
        assert_eq!(parse(format!("\n{BEGIN}\nA=1\0").as_bytes()), None);
        assert_eq!(parse(format!("\n{BEGIN}\n\0{END}\n").as_bytes()), None);
    }

    #[test]
    fn layer_sets_what_differs_and_unsets_what_the_shell_took_out() {
        let shell = vec![
            ("PATH".to_string(), "/opt/homebrew/bin:/usr/bin".to_string()),
            ("HOME".to_string(), "/h".to_string()),
            ("SSL_CERT_FILE".to_string(), "/h/corp.pem".to_string()),
            ("SHLVL".to_string(), "1".to_string()),
        ];
        let ours = os(&[
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/h"),
            ("XPC_FLAGS", "0"),
            ("SHLVL", "3"),
        ]);
        let l = layer(&shell, ours.into_iter(), "zsh");
        assert_eq!(
            l.set,
            vec![
                ("PATH".to_string(), "/opt/homebrew/bin:/usr/bin".to_string()),
                ("SSL_CERT_FILE".to_string(), "/h/corp.pem".to_string()),
            ]
        );
        assert_eq!(l.unset, vec!["XPC_FLAGS".to_string()]);
        assert_eq!(l.path(), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!(l.shell.as_deref(), Some("zsh -l -i"));
    }

    #[test]
    fn off_is_the_inherited_environment() {
        assert_eq!(base(false, Duration::ZERO), Base::default());
    }

    fn script_shell(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fakesh");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn a_shell_that_hangs_is_given_up_within_the_timeout() {
        let d = tempfile::tempdir().unwrap();
        // Ignores its arguments and sleeps, with a child of its own that
        // holds the pipe: both must go.
        let sh = script_shell(d.path(), "sleep 30 & sleep 30");
        let t = Instant::now();
        let e = capture(&sh, Duration::from_millis(400)).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        assert!(e.contains("took over"), "{e}");
    }

    #[test]
    fn a_shell_that_prints_garbage_is_a_reason_not_a_value() {
        let d = tempfile::tempdir().unwrap();
        let sh = script_shell(d.path(), "echo 'SECRET_TOKEN=hunter2 garbage'; exit 3");
        let e = capture(&sh, Duration::from_secs(3)).unwrap_err();
        assert!(e.contains("exited with 3"), "{e}");
        assert!(!e.contains("hunter2"), "{e}");
        let sh = script_shell(d.path(), "echo garbage");
        let e = capture(&sh, Duration::from_secs(3)).unwrap_err();
        assert!(e.contains("printed no environment"), "{e}");
    }

    #[test]
    fn a_shell_that_is_not_there_is_a_reason() {
        let e = capture(Path::new("/nonexistent/zsh"), Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("did not start"), "{e}");
    }

    /// A real zsh with its startup files in a scratch `ZDOTDIR`: exports
    /// in `.zshrc` (interactive only) and in `.zprofile` (login only) both
    /// arrive, through printing rc files.
    #[test]
    fn zsh_exports_from_zshrc_and_zprofile_arrive() {
        let Ok(zsh) = which::which("zsh") else {
            eprintln!("no zsh here: skipped");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".zprofile"),
            "export HTTPS_PROXY=http://proxy.corp.example:8080\n",
        )
        .unwrap();
        std::fs::write(
            d.path().join(".zshrc"),
            "echo 'rc noise'\nexport REQUESTS_CA_BUNDLE=/corp/ca.pem\nexport SSL_CERT_FILE=/corp/ca.pem\n[[ -n $ISSEI_SHELL_ENV ]] && export SAW_MARK=1\n",
        )
        .unwrap();
        // ZDOTDIR for the shell only (the test process's env is shared),
        // through a wrapper that passes `-l -i -c …` on.
        let sh = script_shell(
            d.path(),
            &format!(
                "ZDOTDIR='{}' exec '{}' \"$@\"",
                d.path().display(),
                zsh.display()
            ),
        );
        let got = capture(&sh, TIMEOUT).unwrap();
        let get = |k: &str| got.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("HTTPS_PROXY"), Some("http://proxy.corp.example:8080"));
        assert_eq!(get("REQUESTS_CA_BUNDLE"), Some("/corp/ca.pem"));
        assert_eq!(get("SSL_CERT_FILE"), Some("/corp/ca.pem"));
        assert_eq!(get("SAW_MARK"), Some("1"));
        assert_eq!(get(MARK_VAR), None, "the mark is not passed on");
        assert_eq!(get("SHLVL"), None);
    }
}
