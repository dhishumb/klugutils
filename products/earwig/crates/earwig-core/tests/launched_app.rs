//! A launched launcher (`sh -c '... python3 server ...; :'`, as `uv run`
//! or `npm start` would be) is described by the server it starts: the
//! overview names the listening Python child, not the shell, and its
//! project carries both the folder and the manifest's name. Nothing is
//! loaded into the program (in-process helpers off, so nothing is written
//! to earwig's data directory); only processes this test starts are
//! stopped.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use earwig_core::{Event, InProcessOptions, RuntimeKind, Session, SessionOptions};

struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn python() -> Option<String> {
    for p in [
        "/opt/homebrew/bin/python3",
        "/usr/local/bin/python3",
        "/usr/bin/python3",
    ] {
        let ok = std::process::Command::new(p)
            .args(["-c", "import http.server"])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(p.to_string());
        }
    }
    None
}

#[test]
fn a_launcher_is_named_after_the_server_it_starts() {
    let Some(py) = python() else {
        eprintln!("skipped: no python3");
        return;
    };
    let dir = std::env::temp_dir().join(format!("earwig-launched-{}/shop-api", std::process::id()));
    let _t = Tmp(dir.parent().unwrap().to_path_buf());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"orders-service\"\n",
    )
    .unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // `; :` keeps the shell as the parent (no exec in place), like a
    // launcher that waits for its child.
    // socketserver, not http.server's HTTPServer: its reverse lookup of
    // the address can take seconds on some machines.
    let server = format!(
        "import socketserver, http.server; socketserver.TCPServer(('127.0.0.1', {port}), http.server.SimpleHTTPRequestHandler).serve_forever()"
    );
    let script = format!(
        "cd '{}' && '{py}' -c \"{server}\" >/dev/null 2>&1; :",
        dir.display()
    );
    let s = Session::launch_with(
        &["/bin/sh", "-c", &script],
        SessionOptions {
            in_process: InProcessOptions::OFF,
            capture: false,
            ..SessionOptions::default()
        },
    )
    .unwrap();
    let rx = s.subscribe();
    let until = Instant::now() + Duration::from_secs(30);
    let mut first = None;
    while Instant::now() < until {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(env) => {
                if let Event::Overview(o) = env.event {
                    first = Some(o);
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    s.stop();
    let o = first.expect("an overview");
    assert_ne!(o.process.pid, s.pid(), "not the shell: {:?}", o.process);
    assert!(
        o.process.name.starts_with("python") || o.process.name == "Python",
        "{}",
        o.process.name
    );
    assert_eq!(
        o.code.runtime.as_ref().map(|r| r.kind),
        Some(RuntimeKind::Python)
    );
    assert!(o.network.listening.iter().any(|l| l.port == port));
    let p = o.code.project.expect("a project");
    assert_eq!(p.name.as_deref(), Some("shop-api"));
    assert_eq!(p.package.as_deref(), Some("orders-service"));
    assert_eq!(
        p.display_name(earwig_core::ProjectNaming::Package),
        Some("orders-service")
    );
    assert_eq!(
        p.other_name(earwig_core::ProjectNaming::Package),
        Some(("Folder", "shop-api"))
    );
    // The shell's tree is gone after stop.
    let until = Instant::now() + Duration::from_secs(5);
    while earwig_core::platform::is_alive(o.process.pid) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!earwig_core::platform::is_alive(o.process.pid));
}

/// The server a launched launcher starts belongs to the launched session
/// (reported 2026-12-23: "it says restart under earwig but never does":
/// the window opened the Python child of `uv run` as a process earwig had
/// not started). `owns` says so from the process tree, `app_pid` is the
/// server, `member_pids` lists it; a session attached to the server owns
/// only the server, and nothing is owned once the program stopped.
#[test]
fn a_launchers_server_belongs_to_the_launched_session() {
    let Some(py) = python() else {
        eprintln!("skipped: no python3");
        return;
    };
    let dir = std::env::temp_dir().join(format!("earwig-owned-{}", std::process::id()));
    let _t = Tmp(dir.clone());
    std::fs::create_dir_all(&dir).unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let server = format!(
        "import socketserver, http.server; socketserver.TCPServer(('127.0.0.1', {port}), http.server.SimpleHTTPRequestHandler).serve_forever()"
    );
    // A launcher that stays the parent and waits, as `uv run` does.
    std::fs::write(
        dir.join("wrap.py"),
        "import subprocess, sys\nsys.exit(subprocess.call([sys.executable, '-c', sys.argv[1]]))\n",
    )
    .unwrap();
    let wrap = dir.join("wrap.py");
    let s = Session::launch_with(
        &[py.as_str(), wrap.to_str().unwrap(), server.as_str()],
        SessionOptions {
            in_process: InProcessOptions::OFF,
            capture: false,
            ..SessionOptions::default()
        },
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while s.app_pid() == s.pid() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let server_pid = s.app_pid();
    assert_ne!(
        server_pid,
        s.pid(),
        "the session follows the listening child"
    );
    let parent = earwig_core::platform::proc_status(server_pid).unwrap().ppid;
    assert_eq!(parent, s.pid(), "the server is the launcher's child");
    assert!(s.owns(s.pid()));
    assert!(s.owns(server_pid), "the launcher's child is the session's");
    assert!(s.member_pids().contains(&server_pid));
    assert!(
        !s.owns(std::process::id()),
        "not the process that started it"
    );
    assert!(!s.owns(1));
    // Attached to the server: only the server.
    let a = Session::attach(server_pid).unwrap();
    assert!(a.owns(server_pid));
    assert!(!a.owns(s.pid()));
    assert_eq!(a.member_pids(), vec![server_pid]);
    a.stop();
    s.stop();
    let until = Instant::now() + Duration::from_secs(5);
    while earwig_core::platform::is_alive(server_pid) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!earwig_core::platform::is_alive(server_pid));
    assert!(!s.owns(server_pid), "an ended session owns nothing");
    assert!(s.member_pids().is_empty());
}
