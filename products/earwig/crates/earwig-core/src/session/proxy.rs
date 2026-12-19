//! A session's HTTPS proxy (cargo feature `proxy`): started before a
//! launched program so its variables can be set, then pumped into the
//! session's events and linked to the program's connections.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::Finisher;
use super::conns::Tracker;
use super::hub::Hub;
use crate::error::{Error, Result};
use crate::event::{Event, Notice};
use crate::model::{HostSource, Protocol};
use crate::proxy::{Proxy, ProxyEvent, ProxyOptions};

pub(crate) struct Running {
    proxy: Proxy,
    rx: Receiver<ProxyEvent>,
}

impl Running {
    /// `attribute`: name each client's process on its flows (for proxies
    /// without a launched program, whose clients are arbitrary).
    pub(crate) fn start(
        opts: &ProxyOptions,
        reveal: bool,
        ids: Arc<AtomicU64>,
        attribute: bool,
    ) -> Result<Running> {
        let mut o = opts.clone();
        o.reveal_secrets |= reveal;
        let (proxy, rx) = Proxy::start_with(o, ids, attribute).map_err(Error::Proxy)?;
        Ok(Running { proxy, rx })
    }

    pub(crate) fn addr(&self) -> SocketAddr {
        self.proxy.addr()
    }

    pub(crate) fn env_vars(&self) -> Vec<(String, String)> {
        self.proxy.env_vars()
    }
}

fn lock(t: &Mutex<Tracker>) -> std::sync::MutexGuard<'_, Tracker> {
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// Forward one proxy event into the session.
fn forward(hub: &Hub, tracker: Option<&Mutex<Tracker>>, addr: SocketAddr, e: ProxyEvent) {
    match e {
        ProxyEvent::Flow(mut f) => {
            if let Some(t) = tracker {
                // The program's connection to the proxy: link the flow to
                // it and name it after the real destination.
                let changed = {
                    let mut t = lock(t);
                    match t.find(Protocol::Tcp, f.local, addr) {
                        Some(id) => {
                            f.connection_id = Some(id);
                            f.pid = t.pid_of(id);
                            match f.host.as_deref() {
                                Some(h) => t.set_host(id, h, HostSource::Proxy),
                                None => Vec::new(),
                            }
                        }
                        None => Vec::new(),
                    }
                };
                for c in changed {
                    hub.emit(Event::Connection(c));
                }
            }
            hub.emit(Event::Flow(f));
        }
        ProxyEvent::Notice(level, message) => hub.emit(Event::Notice(Notice { level, message })),
        ProxyEvent::Status(s) => hub.emit(Event::Proxy(s)),
    }
}

/// Pump the proxy's events into `hub` until the session stops or the
/// returned finisher runs (which stops the proxy, joining its threads,
/// and forwards its last flows before returning).
pub(crate) fn pump(hub: Arc<Hub>, tracker: Option<Arc<Mutex<Tracker>>>, run: Running) -> Finisher {
    // The start status now, so `Session::proxy_addr` works as soon as the
    // session is returned.
    for e in run.rx.try_iter() {
        forward(&hub, tracker.as_deref(), run.proxy.addr(), e);
    }
    let done = Arc::new(AtomicBool::new(false));
    let d = Arc::clone(&done);
    let handle = std::thread::Builder::new()
        .name("earwig-proxy-pump".into())
        .spawn(move || {
            let Running { mut proxy, rx } = run;
            let addr = proxy.addr();
            let t = tracker.as_deref();
            while !d.load(Ordering::Acquire) && !hub.stopping() {
                if let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
                    forward(&hub, t, addr, e);
                }
            }
            proxy.stop();
            drop(proxy);
            for e in rx.try_iter() {
                forward(&hub, t, addr, e);
            }
        })
        .ok();
    Box::new(move || {
        done.store(true, Ordering::Release);
        if let Some(h) = handle {
            let _ = h.join();
        }
    })
}
