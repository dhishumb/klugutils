//! Real processes: a throwaway Python HTTP server started in a
//! pseudo-terminal (as when run from Terminal), then attached to, tapped
//! and restarted under earwig. Only processes this test starts are
//! stopped.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use earwig_core::{
    Event, FlowKind, NoticeLevel, RestartOptions, RuntimeKind, Session, SessionOptions, StreamKind,
};

const SERVER: &str = r#"
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        body = b"hello from " + self.path.encode()
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, fmt, *args):
        host, port = self.client_address[:2]
        print(f'INFO:     {host}:{port} - "{self.requestline}" {args[1]} OK', flush=True)
print("INFO:     Uvicorn-ish server running", flush=True)
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
"#;

struct Fixture {
    dir: PathBuf,
    script: Child,
    port: u16,
    pid: u32,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Only what this test started: the `script` wrapper (and so its
        // server) and, if still there, the server.
        let _ = Command::new("/bin/kill").arg(self.pid.to_string()).status();
        let _ = self.script.kill();
        let _ = self.script.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The pid listening on `port`.
fn listener_pid(port: u16) -> Option<u32> {
    earwig_core::list_listeners()
        .ok()?
        .into_iter()
        .find(|l| l.port == port)
        .map(|l| l.pid)
}

fn get(port: u16, path: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn start_server() -> Option<Fixture> {
    let python = ["/usr/bin/python3", "/opt/homebrew/bin/python3"]
        .into_iter()
        .find(|p| Path::new(p).exists())?;
    let dir = std::env::temp_dir()
        .join(format!("earwig-ux-real-{}", std::process::id()))
        .canonicalize()
        .unwrap_or_else(|_| {
            let d = std::env::temp_dir().join(format!("earwig-ux-real-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            d.canonicalize().unwrap()
        });
    std::fs::write(dir.join("server.py"), SERVER).unwrap();
    std::fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"tiny-api\"\ndependencies = [\"uvicorn\"]\n",
    )
    .unwrap();
    let port = free_port();
    // `script` gives the server a pseudo-terminal, as Terminal would.
    let mut script = Command::new("/usr/bin/script");
    if cfg!(target_os = "linux") {
        // util-linux: the command is one string after -c, the file last.
        script.args([
            "-q",
            "-c",
            &format!("exec {python} server.py {port}"),
            "/dev/null",
        ]);
    } else {
        script.args(["-q", "/dev/null", python, "server.py", &port.to_string()]);
    }
    let script = script
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = wait("the server to listen", 30, || listener_pid(port));
    Some(Fixture {
        dir,
        script,
        port,
        pid,
    })
}

#[test]
fn attach_overview_tap_and_restart_a_server_in_a_terminal() {
    let Some(fx) = start_server() else {
        eprintln!("no python3; skipped");
        return;
    };
    let opts = SessionOptions {
        capture: false,
        ..SessionOptions::default()
    };
    let s = Session::attach_with(fx.pid, opts.clone()).unwrap();

    // Overview: what it is and where its output goes.
    let o = wait("the overview", 20, || s.overview());
    assert_eq!(o.process.pid, fx.pid);
    assert_eq!(o.process.cwd.as_deref(), fx.dir.to_str());
    assert!(
        o.process.argv.iter().any(|a| a == "server.py"),
        "{:?}",
        o.process.argv
    );
    assert_eq!(
        o.process.stdout.kind,
        StreamKind::Terminal,
        "{:?}",
        o.process.stdout
    );
    // A pseudo-terminal: /dev/ttysNNN on macOS, /dev/pts/N on Linux.
    let tty = o.process.tty.as_deref().unwrap();
    assert!(
        tty.starts_with("/dev/ttys") || tty.starts_with("/dev/pts/"),
        "{tty}"
    );
    let rt = o.code.runtime.as_ref().unwrap();
    assert_eq!(rt.kind, RuntimeKind::Python);
    // The project is named after its folder, as in the listener list;
    // the manifest's name is kept as the package.
    let project = o.code.project.as_ref().unwrap();
    let folder = fx.dir.file_name().unwrap().to_str().unwrap();
    assert_eq!(project.name.as_deref(), Some(folder));
    assert_eq!(project.package.as_deref(), Some("tiny-api"));
    let listed = earwig_core::list_listeners()
        .unwrap()
        .into_iter()
        .find(|l| l.pid == fx.pid)
        .and_then(|l| l.app)
        .expect("the server is listed");
    assert_eq!(listed.project.as_deref(), project.name.as_deref());
    assert_eq!(listed.runtime, rt.kind);
    assert!(o.code.frameworks.iter().any(|f| f == "uvicorn"));
    assert!(o.network.listening.iter().any(|l| l.port == fx.port));
    assert!(o.env.names.iter().any(|n| n == "PATH"));
    // Values only on request, and redacted by default.
    assert!(
        s.environment(false)
            .unwrap()
            .iter()
            .all(|e| e.value.is_none())
    );

    // Logs: the terminal is explained, the unified log is not followed.
    let notice = wait("the terminal notice", 20, || {
        s.notices()
            .into_iter()
            .find(|n| n.message.contains("prints to its terminal"))
    });
    assert_eq!(notice.level, NoticeLevel::Warn);
    assert!(!s.unified_log_running());

    // Tap: a request through it is decoded in full.
    let st = s.start_tap(None, None).unwrap();
    let tap_port: u16 = st
        .listen
        .as_deref()
        .and_then(|a| a.rsplit(':').next())
        .and_then(|p| p.parse().ok())
        .unwrap();
    let body = get(tap_port, "/through-tap");
    assert!(body.contains("hello from /through-tap"), "{body}");
    let f = wait("the tapped flow", 10, || {
        s.flows(&Default::default())
            .into_iter()
            .find(|f| f.tapped && f.response.as_ref().and_then(|r| r.status) == Some(200))
    });
    assert_eq!(
        f.http.as_ref().unwrap().path.as_deref(),
        Some("/through-tap")
    );
    wait("the tap's request count", 5, || {
        (s.tap_status().unwrap().requests >= 1).then_some(())
    });
    s.stop_tap();

    // Restart under earwig.
    let plan = s.restart_plan().unwrap();
    assert_eq!(plan.target.pid, fx.pid, "{}", plan.why);
    assert!(
        plan.why.contains("not part of a wrapper") || plan.why.contains("shell"),
        "{}",
        plan.why
    );
    assert_eq!(plan.cwd, fx.dir.to_str().unwrap());
    assert!(plan.env_added.iter().any(|(k, _)| k == "PYTHONUNBUFFERED"));
    assert_eq!(plan.ports, vec![fx.port]);
    let ropts = RestartOptions {
        term_timeout: Duration::from_secs(4),
        ..RestartOptions::default()
    };
    // earwig's helpers inside the restarted app (off by default), written
    // to the fixture's folder, never to the real data directory.
    let opts = SessionOptions {
        in_process: earwig_core::InProcessOptions {
            helpers_dir: Some(fx.dir.join("earwig-helpers")),
            ..earwig_core::InProcessOptions::ON
        },
        ..opts
    };
    let new = s.restart(&plan, &ropts, opts).unwrap();
    let rx = new.subscribe();
    // The old process is gone; the port is served by earwig's child.
    assert!(
        !earwig_core::platform::is_alive(fx.pid) || {
            std::thread::sleep(Duration::from_secs(1));
            !earwig_core::platform::is_alive(fx.pid)
        }
    );
    let owner = wait("the restarted server to listen", 30, || {
        listener_pid(fx.port)
    });
    assert_eq!(owner, new.pid());
    assert!(new.info().launched);
    let body = get(fx.port, "/after-restart");
    assert!(body.contains("hello from /after-restart"), "{body}");
    // Its output arrives as log records with access fields. The request
    // itself is a Traffic row: read in-process (earwig started it), or,
    // when macOS keeps earwig's interposer out of the interpreter, from
    // the access log.
    let deadline = Instant::now() + Duration::from_secs(15);
    let (mut access_log, mut access_flow) = (None, None);
    while Instant::now() < deadline && (access_log.is_none() || access_flow.is_none()) {
        if let Ok(env) = rx.recv_timeout(Duration::from_millis(200)) {
            match env.event {
                Event::Log(l) if l.access.is_some() => access_log = Some(l),
                Event::Flow(f)
                    if f.kind == FlowKind::AccessLog
                        || (f.in_process
                            && f.response.is_some()
                            && f.http.as_ref().and_then(|h| h.path.as_deref())
                                == Some("/after-restart")) =>
                {
                    access_flow = Some(f)
                }
                _ => {}
            }
        }
    }
    let l = access_log.expect("an access-log record");
    let a = l.access.unwrap();
    assert_eq!(
        (a.method.as_str(), a.path.as_str(), a.status),
        ("GET", "/after-restart", Some(200))
    );
    let f = access_flow.expect("a request row");
    assert_eq!(f.response.as_ref().unwrap().status, Some(200));
    assert!(f.in_process || f.note.as_deref().unwrap().contains("access log"));
    assert!(
        new.notices()
            .iter()
            .any(|n| n.message.contains(&format!("was {} ", plan.target.label())))
    );
    new.stop();
    drop(s);
    drop(fx);
}
