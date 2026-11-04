//! A loopback fake Valkey Cluster for the routing tests: node 0 is the
//! seed (the configuration endpoint: it owns no slot), nodes 1.. are
//! primaries, each with its own keyspace. Every node answers `CLUSTER
//! SLOTS` from the layout the test publishes, and a key command by the
//! layout that is real: a key whose slot another node owns gets `MOVED`,
//! a key missing from a migrating slot `ASK` (served on the importing
//! node only after `ASKING` on that connection). `ring` makes every node
//! answer `MOVED` to the next primary (the loop / bound tests). Every
//! command, every batch (one client write) and every accept is
//! recorded per node. No clock: what changes, the test changes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::cluster::{key_of, key_slot, slots_reply};
use super::fake::{Keys, reply};
use super::{Resp, decode, encode};

/// `(start, end, node)` slot ranges.
pub type Layout = Vec<(u16, u16, usize)>;

/// Two primaries: node 1 slots 0..8191, node 2 the rest.
pub fn halves() -> Layout {
    vec![(0, 8191, 1), (8192, 16383, 2)]
}

/// `base` with the one slot `slot` owned by `node`.
pub fn moving(base: &Layout, slot: u16, node: usize) -> Layout {
    let mut out = Vec::new();
    for &(s, e, n) in base {
        if slot < s || slot > e {
            out.push((s, e, n));
            continue;
        }
        if s < slot {
            out.push((s, slot - 1, n));
        }
        out.push((slot, slot, node));
        if slot < e {
            out.push((slot + 1, e, n));
        }
    }
    out
}

/// The node `layout` gives `slot`.
pub fn owner(layout: &Layout, slot: u16) -> usize {
    layout
        .iter()
        .find(|(s, e, _)| (*s..=*e).contains(&slot))
        .map(|r| r.2)
        .unwrap_or(0)
}

/// What the test controls.
#[derive(Default)]
pub struct State {
    /// What `CLUSTER SLOTS` says.
    pub published: Layout,
    /// Published after the first `CLUSTER SLOTS` is answered (a
    /// resharding that finished right after discovery).
    pub then: Option<Layout>,
    /// Who really owns each slot.
    pub actual: Layout,
    /// Slot -> the node it is migrating to.
    pub migrating: HashMap<u16, usize>,
    /// Every key command answers `MOVED` to the next primary.
    pub ring: bool,
    /// Instead of the layout, `CLUSTER SLOTS` answers this error.
    pub slots_error: Option<String>,
}

/// One node's records.
#[derive(Default)]
pub struct Rec {
    pub log: Mutex<Vec<String>>,
    pub batches: Mutex<Vec<Vec<String>>>,
    pub accepts: AtomicUsize,
}

/// A running fake cluster.
pub struct Cluster {
    pub ports: Vec<u16>,
    pub recs: Vec<Arc<Rec>>,
    pub state: Arc<Mutex<State>>,
}

impl Cluster {
    /// The commands node `n` answered.
    pub fn log(&self, n: usize) -> Vec<String> {
        self.recs[n]
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The batches node `n` answered.
    pub fn batches(&self, n: usize) -> Vec<Vec<String>> {
        self.recs[n]
            .batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Connections node `n` accepted.
    pub fn accepts(&self, n: usize) -> usize {
        self.recs[n].accepts.load(Ordering::Relaxed)
    }
    /// Change what the test controls.
    pub fn with(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
    }
    /// The seed's URL (`auth`: `user:pass@` or empty).
    pub fn url(&self, auth: &str) -> String {
        format!("redis://{auth}127.0.0.1:{}", self.ports[0])
    }
}

/// `count` key names starting `prefix` whose slots `layout` gives node `n`.
pub fn names_on(layout: &Layout, n: usize, prefix: &str, count: usize) -> Vec<String> {
    (0..)
        .map(|i| format!("{prefix}{i}"))
        .filter(|k| owner(layout, key_slot(k.as_bytes())) == n)
        .take(count)
        .collect()
}

/// Serve a seed and `keyspaces.len()` primaries (call inside a runtime);
/// `keyspaces[i]` is node `i + 1`'s.
pub async fn serve(keyspaces: Vec<Keys>, state: State) -> Cluster {
    let nodes = keyspaces.len() + 1;
    let mut listeners = Vec::new();
    let mut ports = Vec::new();
    for _ in 0..nodes {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        ports.push(l.local_addr().unwrap().port());
        listeners.push(l);
    }
    let state = Arc::new(Mutex::new(state));
    let recs: Vec<Arc<Rec>> = (0..nodes).map(|_| Arc::default()).collect();
    let spaces: Arc<Vec<Keys>> = Arc::new(
        std::iter::once(Keys::new())
            .chain(keyspaces)
            .collect::<Vec<_>>(),
    );
    for (n, l) in listeners.into_iter().enumerate() {
        let (state, rec, spaces, ports) = (
            state.clone(),
            recs[n].clone(),
            spaces.clone(),
            ports.clone(),
        );
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                rec.accepts.fetch_add(1, Ordering::Relaxed);
                let (state, rec, spaces, ports) =
                    (state.clone(), rec.clone(), spaces.clone(), ports.clone());
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut asking = false;
                    loop {
                        let mut chunk = vec![0u8; 64 * 1024];
                        let got = s.read(&mut chunk).await.unwrap_or(0);
                        if got == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..got]);
                        let mut batch = Vec::new();
                        let mut out = Vec::new();
                        while let Ok(Some((cmd, used))) = decode(&buf) {
                            buf.drain(..used);
                            let Resp::Array(parts) = cmd else {
                                return;
                            };
                            let args: Vec<String> = parts.iter().filter_map(|p| p.text()).collect();
                            let line = args.join(" ");
                            rec.log
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(line.clone());
                            batch.push(line);
                            let r = answer(n, &args, &mut asking, &state, &spaces, &ports);
                            out.extend_from_slice(&encode(&r));
                        }
                        if batch.is_empty() {
                            continue;
                        }
                        rec.batches
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(batch);
                        if s.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
    }
    Cluster { ports, recs, state }
}

fn answer(
    n: usize,
    args: &[String],
    asking: &mut bool,
    state: &Mutex<State>,
    spaces: &[Keys],
    ports: &[u16],
) -> Resp {
    let was_asking = std::mem::take(asking);
    let upper = args[0].to_ascii_uppercase();
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    if upper == "ASKING" {
        *asking = true;
        return Resp::Simple("OK".into());
    }
    if upper == "CLUSTER" {
        if let Some(e) = &st.slots_error {
            return Resp::Error(e.clone());
        }
        let ranges: Vec<(u16, u16, &str, u16)> = st
            .published
            .iter()
            // Node 2's host left empty: "the node that answered" (all
            // nodes are 127.0.0.1 here).
            .map(|&(s, e, o)| (s, e, if o == 2 { "" } else { "127.0.0.1" }, ports[o]))
            .collect();
        let r = slots_reply(&ranges);
        if let Some(next) = st.then.take() {
            st.published = next;
        }
        return r;
    }
    let argv: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
    if let Some(key) = key_of(&argv) {
        let slot = key_slot(key);
        let primaries = ports.len() - 1;
        if st.ring {
            let next = n % primaries + 1;
            return Resp::Error(format!("MOVED {slot} 127.0.0.1:{}", ports[next]));
        }
        let own = owner(&st.actual, slot);
        let k = String::from_utf8_lossy(key).into_owned();
        if own != n {
            let imported = st.migrating.get(&slot) == Some(&n);
            if !(was_asking && imported) {
                return Resp::Error(format!("MOVED {slot} 127.0.0.1:{}", ports[own]));
            }
        } else if let Some(&to) = st.migrating.get(&slot)
            && !spaces[n].contains_key(&k)
        {
            return Resp::Error(format!("ASK {slot} 127.0.0.1:{}", ports[to]));
        }
    }
    drop(st);
    reply(&spaces[n], args)
}
