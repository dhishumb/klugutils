//! Reverse DNS on a background thread, cached. One resolver per session:
//! no global state.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::aging::AgedMap;
use crate::model::{Millis, now_ms};

/// Names kept; past this the ones unused for a day go, then the least
/// recently used.
const MAX_DONE: usize = 8192;
/// Lookups queued at once; past this new addresses wait for a later call.
const MAX_PENDING: usize = 1024;

struct Cache {
    /// The name (or none), let go after a day unused (and looked up
    /// again if asked): a session can watch a program for days.
    done: AgedMap<IpAddr, Option<String>>,
    pending: HashSet<IpAddr>,
}

impl Default for Cache {
    fn default() -> Self {
        Cache {
            done: AgedMap::new(MAX_DONE),
            pending: HashSet::new(),
        }
    }
}

impl Cache {
    /// The cached answer for `ip`, `Some(None)` meaning no name; marks
    /// it used. Also sweeps now and then.
    fn get(&mut self, ip: IpAddr, now: Millis) -> Option<Option<String>> {
        self.done.tick(now);
        self.done.get(&ip, now).cloned()
    }

    fn put(&mut self, ip: IpAddr, name: Option<String>, now: Millis) {
        self.pending.remove(&ip);
        self.done.insert(ip, name, now);
    }

    /// Whether a lookup should be queued for `ip`.
    fn queue(&mut self, ip: IpAddr) -> bool {
        self.pending.len() < MAX_PENDING && self.pending.insert(ip)
    }
}

/// The name an address has without asking anyone: `localhost` for a
/// loopback address. Used wherever a connection is named, including
/// where no lookup may be made (a connection capture has just learnt
/// of), so a loopback peer is named the same way on every path.
pub(crate) fn local_name(ip: IpAddr) -> Option<String> {
    ip.is_loopback().then(|| "localhost".to_string())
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
                        c.put(ip, name, now_ms());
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
        if let Some(name) = local_name(ip) {
            return Some(name);
        }
        let Ok(mut c) = self.cache.lock() else {
            return None;
        };
        if let Some(name) = c.get(ip, now_ms()) {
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
    use crate::aging::UNUSED_MS;

    #[test]
    fn names_are_bounded_and_go_after_a_day_unused() {
        let mut c = Cache::default();
        let t0 = 1_000_000;
        let ip = |n: u32| IpAddr::from(std::net::Ipv4Addr::from(0x0a00_0000 + n));
        assert!(c.queue(ip(1)));
        assert!(!c.queue(ip(1)));
        c.put(ip(1), Some("one".into()), t0);
        assert!(c.pending.is_empty());
        let hour = 3_600_000;
        assert_eq!(c.get(ip(1), t0 + hour), Some(Some("one".into())));
        // A day after its last use it is gone (asked again later).
        assert_eq!(c.get(ip(1), t0 + hour + UNUSED_MS), None);
        assert!(c.done.is_empty());
        // Never more than MAX_DONE names: the unused go first.
        for n in 0..MAX_DONE as u32 {
            c.put(ip(n), None, t0);
        }
        c.put(
            ip(MAX_DONE as u32 + 100),
            Some("fresh".into()),
            t0 + UNUSED_MS,
        );
        assert_eq!(c.done.len(), 1);
        for n in 0..MAX_DONE as u32 + 10 {
            c.put(ip(n), None, t0);
        }
        assert!(c.done.len() <= MAX_DONE);
        // Nobody asks for days: a sweep lets the names go anyway.
        assert_eq!(c.get(ip(5), t0 + 3 * UNUSED_MS), None);
        assert!(c.done.is_empty());
        // Pending lookups are bounded too.
        let mut p = Cache::default();
        for n in 0..MAX_PENDING as u32 {
            assert!(p.queue(ip(n)));
        }
        assert!(!p.queue(ip(MAX_PENDING as u32)));
    }
}
