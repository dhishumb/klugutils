//! Reverse DNS on a background thread, cached. One resolver per session:
//! no global state.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Names kept; past this the ones unused for a day go, then all.
const MAX_DONE: usize = 8192;
/// Lookups queued at once; past this new addresses wait for a later call.
const MAX_PENDING: usize = 1024;
/// A name unused this long is let go (and looked up again if asked):
/// a session can watch a program for days.
const UNUSED: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
struct Cache {
    /// The name (or none) and when it was last asked for.
    done: HashMap<IpAddr, (Option<String>, Instant)>,
    pending: HashSet<IpAddr>,
}

impl Cache {
    /// The cached answer for `ip`, `Some(None)` meaning no name; marks
    /// it used. Names unused for [`UNUSED`] are dropped first.
    fn get(&mut self, ip: IpAddr, now: Instant) -> Option<Option<String>> {
        let e = self.done.get_mut(&ip)?;
        if now.saturating_duration_since(e.1) >= UNUSED {
            self.done.remove(&ip);
            return None;
        }
        e.1 = now;
        Some(e.0.clone())
    }

    fn put(&mut self, ip: IpAddr, name: Option<String>, now: Instant) {
        self.pending.remove(&ip);
        if self.done.len() >= MAX_DONE {
            self.done
                .retain(|_, (_, used)| now.saturating_duration_since(*used) < UNUSED);
        }
        if self.done.len() >= MAX_DONE {
            self.done.clear();
        }
        self.done.insert(ip, (name, now));
    }

    /// Whether a lookup should be queued for `ip`.
    fn queue(&mut self, ip: IpAddr) -> bool {
        self.pending.len() < MAX_PENDING && self.pending.insert(ip)
    }
}

pub(crate) struct Resolver {
    cache: Arc<Mutex<Cache>>,
    tx: Sender<IpAddr>,
}

impl Resolver {
    /// Start the worker thread. It exits when the resolver is dropped.
    pub(crate) fn new() -> Resolver {
        let (tx, rx) = mpsc::channel::<IpAddr>();
        let cache = Arc::new(Mutex::new(Cache::default()));
        let worker = Arc::clone(&cache);
        let _ = thread::Builder::new()
            .name("earwig-dns".into())
            .spawn(move || {
                for ip in rx {
                    let name = dns_lookup::lookup_addr(&ip)
                        .ok()
                        .filter(|n| n.parse::<IpAddr>().is_err() && !n.is_empty());
                    if let Ok(mut c) = worker.lock() {
                        c.put(ip, name, Instant::now());
                    }
                }
            });
        Resolver { cache, tx }
    }

    /// The name for `ip` if resolved; queues a lookup the first time.
    /// `None` both while pending and when there is no name.
    pub(crate) fn lookup(&self, ip: IpAddr) -> Option<String> {
        if ip.is_unspecified() {
            return None;
        }
        if ip.is_loopback() {
            return Some("localhost".into());
        }
        let Ok(mut c) = self.cache.lock() else {
            return None;
        };
        if let Some(name) = c.get(ip, Instant::now()) {
            return name;
        }
        if c.queue(ip) {
            let _ = self.tx.send(ip);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_bounded_and_go_after_a_day_unused() {
        let mut c = Cache::default();
        let t0 = Instant::now();
        let ip = |n: u32| IpAddr::from(std::net::Ipv4Addr::from(0x0a00_0000 + n));
        assert!(c.queue(ip(1)));
        assert!(!c.queue(ip(1)));
        c.put(ip(1), Some("one".into()), t0);
        assert!(c.pending.is_empty());
        let hour = Duration::from_secs(3600);
        assert_eq!(c.get(ip(1), t0 + hour), Some(Some("one".into())));
        // A day after its last use it is gone (asked again later).
        assert_eq!(c.get(ip(1), t0 + hour + UNUSED), None);
        assert!(c.done.is_empty());
        // Never more than MAX_DONE names: the unused go first, then all.
        for n in 0..MAX_DONE as u32 {
            c.put(ip(n), None, t0);
        }
        c.put(ip(1), Some("fresh".into()), t0 + UNUSED);
        assert_eq!(c.done.len(), 1);
        for n in 0..MAX_DONE as u32 + 10 {
            c.put(ip(n), None, t0);
        }
        assert!(c.done.len() <= MAX_DONE);
        // Pending lookups are bounded too.
        let mut p = Cache::default();
        for n in 0..MAX_PENDING as u32 {
            assert!(p.queue(ip(n)));
        }
        assert!(!p.queue(ip(MAX_PENDING as u32)));
    }
}
