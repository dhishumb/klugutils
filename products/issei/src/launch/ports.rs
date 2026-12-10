//! Loopback ports: free? open? pick a debug port.

use std::{
    collections::HashSet,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// Whether nothing listens on `port` on either loopback (both binds
/// succeed; an IPv6-less host counts the v6 bind as free).
pub fn is_free(port: u16) -> bool {
    if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
        return false;
    }
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::AddrNotAvailable || e.raw_os_error() == Some(49),
    }
}

/// One connect attempt to `port` on either loopback.
pub fn tcp_open(port: u16, timeout: Duration) -> bool {
    [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ]
    .iter()
    .any(|a| TcpStream::connect_timeout(a, timeout).is_ok())
}

/// Connect every `interval` until `port` answers or `deadline` passes.
pub async fn probe(port: u16, deadline: Duration, interval: Duration) -> bool {
    let live = AtomicBool::new(true);
    probe_while(port, Some(deadline), interval, &live)
        .await
        .unwrap_or(false)
}

/// [`probe`] with no deadline when `deadline` is `None`, given up
/// (`None`) once `live` is cleared (the run went down).
pub async fn probe_while(
    port: u16,
    deadline: Option<Duration>,
    interval: Duration,
    live: &AtomicBool,
) -> Option<bool> {
    let start = tokio::time::Instant::now();
    loop {
        if !live.load(Ordering::SeqCst) {
            return None;
        }
        for addr in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        ] {
            if tokio::time::timeout(
                interval.max(Duration::from_millis(50)),
                tokio::net::TcpStream::connect(addr),
            )
            .await
            .is_ok_and(|r| r.is_ok())
            {
                return Some(true);
            }
        }
        if deadline.is_some_and(|d| start.elapsed() >= d) {
            return Some(false);
        }
        tokio::time::sleep(interval).await;
    }
}

/// lsof: the system's, else the first on PATH.
fn lsof() -> &'static str {
    if std::path::Path::new("/usr/sbin/lsof").is_file() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    }
}

/// Who listens on TCP `port` (any address), `(pid, process group)`, as
/// lsof sees it. No connection is made.
pub async fn listeners(port: u16) -> std::io::Result<Vec<(u32, u32)>> {
    let out = tokio::process::Command::new(lsof())
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpg"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await?;
    // `p<pid>` then `g<pgid>` per process; nothing (exit 1) when none.
    let mut found = Vec::new();
    let mut pid = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse::<u32>().ok();
        } else if let (Some(g), Some(p)) = (line.strip_prefix('g'), pid)
            && let Ok(g) = g.parse::<u32>()
        {
            found.push((p, g));
        }
    }
    Ok(found)
}

/// Whether debugpy listens on `port` for the app whose process group is
/// `group`: a listener in that group, or one whose command line is
/// debugpy's (`python -m debugpy` hands the port to an adapter process
/// it detaches into a session of its own). Never by connecting: the
/// adapter serves one client, and a probe's connect would be it (a
/// later attach then hangs).
pub async fn debugpy_listening(port: u16, group: u32) -> std::io::Result<bool> {
    for (pid, pgid) in listeners(port).await? {
        if pgid == group {
            return Ok(true);
        }
        let cmd = tokio::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .await?;
        if String::from_utf8_lossy(&cmd.stdout).contains("debugpy") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The debugpy adapters listening on `port`: the process `python -m
/// debugpy --listen 127.0.0.1:<port>` spawns (`…/debugpy/adapter
/// --for-server N --host H --port <port> …`) and detaches with `setsid`
/// and a double fork, so it outlives the app's process group. While a
/// client stays connected it keeps the port, and the next debug run
/// moves to another one. By command line and port only; no connection.
pub async fn debugpy_adapters(port: u16) -> std::io::Result<Vec<u32>> {
    let mut out = Vec::new();
    for (pid, _) in listeners(port).await? {
        let cmd = tokio::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .await?;
        if is_debugpy_adapter_for(&String::from_utf8_lossy(&cmd.stdout), port) {
            out.push(pid);
        }
    }
    Ok(out)
}

/// Whether a `ps` command line is debugpy's server-mode adapter for
/// `port` (`--for-server`, `--port <port>`).
pub fn is_debugpy_adapter_for(command: &str, port: u16) -> bool {
    let toks: Vec<&str> = command.split_whitespace().collect();
    command.contains("debugpy")
        && toks.contains(&"--for-server")
        && toks
            .windows(2)
            .any(|w| w[0] == "--port" && w[1] == port.to_string())
}

/// Whether node's inspector on `port` answers `GET /json/version`
/// (status 200), within `timeout`.
pub async fn inspector_answers(port: u16, timeout: Duration) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let ask = async {
        let mut s =
            tokio::net::TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
        s.write_all(
            format!(
                "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await?;
        let mut buf = [0u8; 64];
        let mut got = Vec::new();
        while got.len() < 12 {
            let n = s.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        std::io::Result::Ok(got)
    };
    match tokio::time::timeout(timeout, ask).await {
        Ok(Ok(got)) => {
            let head = String::from_utf8_lossy(&got);
            head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
        }
        _ => false,
    }
}

/// The first port in `base..base+span` that is neither `taken` nor
/// busy; it is added to `taken`.
pub fn allocate(
    base: u16,
    span: u16,
    taken: &mut HashSet<u16>,
    is_free: &dyn Fn(u16) -> bool,
) -> Option<u16> {
    for p in base..base.saturating_add(span) {
        if !taken.contains(&p) && is_free(p) {
            taken.insert(p);
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_debugpys_server_adapter_for_that_port_is_matched() {
        let adapter = "/w/.venv/bin/python /w/.venv/lib/python3.13/site-packages/debugpy/adapter --for-server 53122 --host 127.0.0.1 --port 5678 --server-access-token abc";
        assert!(is_debugpy_adapter_for(adapter, 5678));
        assert!(!is_debugpy_adapter_for(adapter, 5679), "another port");
        assert!(!is_debugpy_adapter_for(adapter, 56), "the whole number");
        // The app itself, and anything else on the port.
        assert!(!is_debugpy_adapter_for(
            "python -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:5678 server.py",
            5678
        ));
        assert!(!is_debugpy_adapter_for(
            "nc -l --port 5678 --for-server",
            5678
        ));
    }

    #[test]
    fn allocate_skips_taken_and_busy_and_gives_up() {
        let mut taken: HashSet<u16> = [9229].into_iter().collect();
        let busy = |p: u16| p != 9230;
        assert_eq!(allocate(9229, 5, &mut taken, &busy), Some(9231));
        assert!(taken.contains(&9231));
        assert_eq!(allocate(9229, 3, &mut taken, &busy), None);
        assert_eq!(allocate(9229, 0, &mut taken, &|_| true), None);
    }

    #[test]
    fn is_free_and_tcp_open_agree_with_a_listener() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(!is_free(port));
        assert!(tcp_open(port, Duration::from_millis(200)));
        drop(l);
        // The kernel may hold the port briefly after close; give it a moment.
        let freed = (0..40).any(|_| {
            is_free(port) || {
                std::thread::sleep(Duration::from_millis(50));
                false
            }
        });
        assert!(freed, "port {port} still busy after the listener closed");
        assert!(!tcp_open(port, Duration::from_millis(200)));
    }

    #[tokio::test]
    async fn probe_waits_for_a_listener() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(!probe(port, Duration::from_millis(150), Duration::from_millis(30)).await);
        let l = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        assert!(probe(port, Duration::from_secs(2), Duration::from_millis(30)).await);
        drop(l);
    }
}
