//! Signal handling of `earwig run`, `stream` and `export`, run as the
//! real binary with temporary state and CA directories: SIGTERM and SIGINT
//! end them cleanly, `run` takes its program and everything it started
//! down with it, and `--export` / the export file is still written and
//! parses. `stream` and `export` never touch the process they watch.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_earwig");
/// Set for this test binary when it runs as the watched server.
const HELPER: &str = "EARWIG_SIGNAL_TEST_HELPER";

struct Dirs(PathBuf);

impl Dirs {
    fn new(name: &str) -> Dirs {
        let p =
            std::env::temp_dir().join(format!("earwig-signal-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("home")).unwrap();
        Dirs(p)
    }
    /// earwig with every directory it writes in the temporary one.
    fn earwig(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env("HOME", self.0.join("home"))
            .env("EARWIG_STATE_DIR", self.0.join("state"))
            .env("EARWIG_CA_DIR", self.0.join("ca"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A process started by a test, killed (with whatever it started) if the
/// test fails before it ends.
struct Proc {
    child: Child,
    extra: Vec<u32>,
}

impl Proc {
    fn new(child: Child) -> Proc {
        Proc {
            child,
            extra: Vec::new(),
        }
    }
    fn pid(&self) -> u32 {
        self.child.id()
    }
    fn signal(&self, sig: libc::c_int) {
        // SAFETY: signalling a child this test started.
        unsafe {
            libc::kill(self.pid() as libc::pid_t, sig);
        }
    }
    fn wait_for(&mut self, within: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if let Some(st) = self.child.try_wait().unwrap() {
                return Some(st);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for p in &self.extra {
            if alive(*p) {
                // SAFETY: a process this test's child started.
                unsafe {
                    libc::kill(*p as libc::pid_t, libc::SIGKILL);
                }
            }
        }
    }
}

/// Lines of a pipe, as they come.
fn lines(r: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(r).lines() {
            let Ok(l) = l else { break };
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    rx
}

/// The first line `f` accepts within 30 s; the lines read go to `log`.
fn wait_line<T>(
    rx: &Receiver<String>,
    log: &mut Vec<String>,
    mut f: impl FnMut(&str) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(l) => {
                let got = f(&l);
                log.push(l);
                if let Some(v) = got {
                    return v;
                }
            }
            Err(_) => break,
        }
    }
    panic!("line not seen; got: {log:#?}");
}

fn drain(rx: &Receiver<String>, log: &mut Vec<String>) {
    while let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
        log.push(l);
    }
}

/// Exists and is not a zombie waiting for its parent.
fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks.
    if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0 {
        return false;
    }
    let out = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
}

fn gone_within(pid: u32, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !alive(pid)
}

fn export_parses(path: &std::path::Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("no export at {}: {e}", path.display()));
    let v: serde_json::Value = serde_json::from_str(&text).expect("export is JSON");
    assert_eq!(v["format"], "earwig-session", "{}", path.display());
    assert_eq!(v["schema"], 1);
    v
}

/// `earwig run --json --export FILE -- sh -c ...`: a shell that starts a
/// grandchild (`sleep`) and waits. Returns earwig, the shell's and the
/// grandchild's pids.
fn start_run(d: &Dirs, export: &std::path::Path) -> (Proc, u32, u32, Receiver<String>) {
    let mut c = d.earwig(&[
        "run",
        "--json",
        "--no-capture",
        "--no-in-process",
        "--export",
        export.to_str().unwrap(),
        "--",
        "/bin/sh",
        "-c",
        "/bin/sleep 300 & echo \"pids $$ $!\"; wait",
    ]);
    let mut child = c.spawn().unwrap();
    let out = lines(child.stdout.take().unwrap());
    let _err = lines(child.stderr.take().unwrap());
    let mut p = Proc::new(child);
    let mut log = Vec::new();
    let (sh, sleep) = wait_line(&out, &mut log, |l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        let msg = v["event"]["data"]["message"].as_str()?;
        let rest = msg.split("pids ").nth(1)?;
        let mut it = rest.split_whitespace().map(|x| x.parse::<u32>().ok());
        Some((it.next()??, it.next()??))
    });
    p.extra = vec![sh, sleep];
    assert!(alive(sh) && alive(sleep));
    (p, sh, sleep, out)
}

fn run_ends_on(sig: libc::c_int, name: &str) {
    let d = Dirs::new(name);
    let export = d.0.join("run.json");
    let (mut p, sh, sleep, out) = start_run(&d, &export);
    p.signal(sig);
    let st = p
        .wait_for(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("earwig run did not exit after signal {sig}"));
    assert!(st.code().is_some(), "earwig itself died: {st:?}");
    assert!(
        gone_within(sh, Duration::from_secs(5)),
        "the shell {sh} is still running"
    );
    assert!(
        gone_within(sleep, Duration::from_secs(5)),
        "its child {sleep} is still running"
    );
    let mut log = Vec::new();
    drain(&out, &mut log);
    let v = export_parses(&export);
    // It exits with the program's status (the shell, which the signal it
    // passed on ended: a status, or the signal).
    let exit = &v["exit"];
    let want = exit["code"]
        .as_i64()
        .or(exit["signal"].as_i64().map(|s| 128 + s));
    assert_eq!(st.code().map(i64::from), want, "{exit:?}");
    assert_ne!(want, Some(0), "{exit:?}");
    assert!(
        v["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["message"].as_str().is_some_and(|m| m.contains("pids "))),
        "{v}"
    );
}

#[test]
fn run_passes_sigterm_on_and_leaves_nothing_running() {
    run_ends_on(libc::SIGTERM, "run-term");
}

/// A `kill -INT` (not the terminal: stdin is not one, so earwig passes it
/// on).
#[test]
fn run_passes_sigint_on_and_leaves_nothing_running() {
    run_ends_on(libc::SIGINT, "run-int");
}

/// earwig started as a background job of a script has SIGINT ignored; the
/// program it starts must still get the SIGINT earwig passes on.
#[test]
fn run_from_a_background_job_still_passes_sigint_on() {
    let d = Dirs::new("run-bg");
    let export = d.0.join("run.json");
    // `sh -c 'earwig ... &'` ignores SIGINT in the job; `exec` keeps that.
    let script = format!(
        "trap '' INT; exec '{BIN}' run --json --no-capture --no-in-process --export '{}' -- /bin/sh -c 'echo \"pids $$\"; exec /bin/sleep 300'",
        export.display()
    );
    let mut child = Command::new("/bin/sh")
        .args(["-c", &script])
        .env("HOME", d.0.join("home"))
        .env("EARWIG_STATE_DIR", d.0.join("state"))
        .env("EARWIG_CA_DIR", d.0.join("ca"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = lines(child.stdout.take().unwrap());
    let mut p = Proc::new(child);
    let mut log = Vec::new();
    let sleep = wait_line(&out, &mut log, |l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        v["event"]["data"]["message"]
            .as_str()?
            .split("pids ")
            .nth(1)?
            .trim()
            .parse::<u32>()
            .ok()
    });
    p.extra = vec![sleep];
    p.signal(libc::SIGINT);
    let st = p
        .wait_for(Duration::from_secs(20))
        .expect("earwig run did not exit after SIGINT");
    assert_eq!(st.code(), Some(128 + libc::SIGINT), "{st:?}");
    assert!(gone_within(sleep, Duration::from_secs(5)));
    export_parses(&export);
}

/// Run as a watched server (by the tests below, through `HELPER`): listen
/// on 127.0.0.1, print the port, answer every request with 200.
#[test]
fn serve_helper_for_signal_tests() {
    if std::env::var_os(HELPER).is_none() {
        return;
    }
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!("listening on {}", l.local_addr().unwrap().port());
    std::io::stdout().flush().unwrap();
    for s in l.incoming() {
        let Ok(mut s) = s else { continue };
        let mut r = BufReader::new(s.try_clone().unwrap());
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                break;
            }
        }
        let _ = s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n",
        );
    }
}

/// This test binary as a server earwig did not start. Returns it and its
/// port.
fn start_server() -> (Proc, u16) {
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .args([
            "serve_helper_for_signal_tests",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = lines(child.stdout.take().unwrap());
    let p = Proc::new(child);
    let mut log = Vec::new();
    let port = wait_line(&out, &mut log, |l| {
        l.split("listening on ").nth(1)?.trim().parse::<u16>().ok()
    });
    // Keep reading so the server never blocks on a full pipe.
    std::thread::spawn(move || for _ in out {});
    (p, port)
}

fn get(port: u16, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn stream_ends_on(sig: libc::c_int, name: &str) {
    let d = Dirs::new(name);
    let (server, _) = start_server();
    let export = d.0.join("stream.json");
    let mut child = d
        .earwig(&[
            "stream",
            &server.pid().to_string(),
            "--no-capture",
            "--export",
            export.to_str().unwrap(),
        ])
        .spawn()
        .unwrap();
    let out = lines(child.stdout.take().unwrap());
    let _err = lines(child.stderr.take().unwrap());
    let mut p = Proc::new(child);
    let mut log = Vec::new();
    // Piped: JSON events; the first is `started`.
    wait_line(&out, &mut log, |l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        (v["event"]["type"] == "started").then_some(())
    });
    p.signal(sig);
    let st = p
        .wait_for(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("earwig stream did not exit after signal {sig}"));
    assert_eq!(st.code(), Some(0), "{st:?}");
    let v = export_parses(&export);
    assert_eq!(v["info"]["process"]["pid"], server.pid());
    // The watched process is not earwig's: it keeps running.
    assert!(alive(server.pid()));
}

#[test]
fn stream_stops_on_sigterm_and_writes_its_export() {
    stream_ends_on(libc::SIGTERM, "stream-term");
}

#[test]
fn stream_stops_on_sigint_and_writes_its_export() {
    stream_ends_on(libc::SIGINT, "stream-int");
}

/// `earwig export --tap`: a request through the tap, then a signal before
/// `--for` ends: the file is written with that request, the tap closes,
/// and the server keeps running.
fn export_tap_ends_on(sig: libc::c_int, name: &str) {
    let d = Dirs::new(name);
    let (server, port) = start_server();
    let file = d.0.join("export.json");
    let mut child = d
        .earwig(&[
            "export",
            &server.pid().to_string(),
            "--for",
            "120",
            "--no-capture",
            "--tap",
            "-o",
            file.to_str().unwrap(),
        ])
        .spawn()
        .unwrap();
    let _out = lines(child.stdout.take().unwrap());
    let err = lines(child.stderr.take().unwrap());
    let mut p = Proc::new(child);
    let mut log = Vec::new();
    let tap = wait_line(&err, &mut log, |l| {
        let url = l.split("send them to http://").nth(1)?;
        url.split([' ', '/'])
            .next()?
            .rsplit(':')
            .next()?
            .parse::<u16>()
            .ok()
    });
    assert_ne!(tap, port);
    let reply = get(tap, "/through-the-tap");
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    // Give the session a moment to record the exchange.
    std::thread::sleep(Duration::from_millis(500));
    p.signal(sig);
    let st = p
        .wait_for(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("earwig export did not exit after signal {sig}"));
    assert_eq!(st.code(), Some(0), "{st:?}");
    let v = export_parses(&file);
    assert!(
        v["flows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| { f["http"]["path"] == "/through-the-tap" && f["response"]["status"] == 200 }),
        "no tapped request in {}",
        v["flows"]
    );
    // The tap is gone with earwig; the server is untouched.
    assert!(std::net::TcpStream::connect(("127.0.0.1", tap)).is_err());
    assert!(alive(server.pid()));
    assert!(get(port, "/still-there").starts_with("HTTP/1.1 200"));
}

#[test]
fn export_tap_stops_on_sigterm_and_writes_the_file() {
    export_tap_ends_on(libc::SIGTERM, "export-term");
}

#[test]
fn export_tap_stops_on_sigint_and_writes_the_file() {
    export_tap_ends_on(libc::SIGINT, "export-int");
}
