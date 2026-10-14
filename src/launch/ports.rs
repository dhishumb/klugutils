//! Loopback ports: free? open? pick a debug port.

use std::{
    collections::HashSet,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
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
    let start = tokio::time::Instant::now();
    loop {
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
                return true;
            }
        }
        if start.elapsed() >= deadline {
            return false;
        }
        tokio::time::sleep(interval).await;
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
