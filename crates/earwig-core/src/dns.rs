//! Reverse DNS on a background thread, cached. One resolver per session:
//! no global state.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Default)]
struct Cache {
    done: HashMap<IpAddr, Option<String>>,
    pending: HashSet<IpAddr>,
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
                        c.pending.remove(&ip);
                        c.done.insert(ip, name);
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
        if let Some(name) = c.done.get(&ip) {
            return name.clone();
        }
        if c.pending.insert(ip) {
            let _ = self.tx.send(ip);
        }
        None
    }
}
