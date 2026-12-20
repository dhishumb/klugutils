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
