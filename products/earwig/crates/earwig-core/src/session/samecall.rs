//! One call, one Traffic row, in a session that sees a connection from
//! more than one place: earwig's interposer inside a launched program
//! and packet capture outside it, or the interposer at both ends of a
//! call between two processes of the program.
//!
//! The interposer's reading is the one kept (it is the program's own
//! view, on its real ports). Capture stops decoding a connection once the
//! interposer reports it ([`super::hub::Hub::is_in_process`]), but it can
//! report it late: a request waits in the kernel until the app calls
//! `accept`, and capture has decoded it by then. Its row is already in
//! the table, so the interposer's reading of that exchange takes the
//! row over (same id) instead of adding one beside it. A call between
//! two watched processes is shown once, from the server's side, with
//! the caller as its peer; a row the client's end put up first is taken
//! over the same way.
//!
//! Bounded, and what a day has not touched goes ([`crate::aging`]).

use std::net::SocketAddr;

use crate::aging::AgedMap;
use crate::model::{Direction, Flow, FlowKind, Millis};

/// Connections whose rows are remembered for taking over.
pub(crate) const MAX_CONNS: usize = 20_000;
/// Rows remembered per connection (the exchanges a keep-alive connection
/// had before the interposer reported it: one or two in practice).
const PER_CONN: usize = 16;
/// In-process flows placed (each update of a flow finds its row here).
pub(crate) const MAX_FLOWS: usize = 50_000;

/// A connection whichever end looks: its addresses, lower first.
type Conn = (SocketAddr, SocketAddr);

fn conn(a: SocketAddr, b: SocketAddr) -> Conn {
    if a <= b { (a, b) } else { (b, a) }
}

/// A row another reading put up that the interposer's may take over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    id: u64,
    kind: FlowKind,
    /// Put up by packet capture (else by the client end's interposer).
    captured: bool,
    /// When that reading saw the exchange start.
    ts_ms: Millis,
}

/// A request that waited at least this long between arriving (capture)
/// and the app reading it (the interposer) says so on its row.
const WAITED_MS: Millis = 50;

#[derive(Debug)]
pub(crate) struct SameCall {
    shown: AgedMap<Conn, Vec<Shown>>,
    /// In-process flow id → the row it updates, and how long its request
    /// waited before the app read it (when that was long).
    rows: AgedMap<u64, (u64, Option<Millis>)>,
    /// The thread of the caller that last wrote a request on a
    /// connection (its interposer's reading): the server's row of a call
    /// between two watched processes says it ([`Flow::peer_thread`]), so
    /// the call is tied to the caller's step that made it.
    writers: AgedMap<Conn, u64>,
    /// Server rows of such calls shown before the caller's thread was
    /// known (the interposer reports a write after it returns, so the
    /// server can read first): the row to name when it arrives.
    unnamed: AgedMap<Conn, u64>,
}

/// Say on the row that its request waited for the app (what capture
/// knew and the interposer's reading does not).
fn note_wait(f: &mut Flow, waited: Option<Millis>) {
    if let Some(ms) = waited
        && f.note.is_none()
    {
        f.note = Some(format!(
            "the request waited {ms} ms before the app read it (packet capture saw it arrive)"
        ));
    }
}

impl Default for SameCall {
    fn default() -> Self {
        SameCall::new(MAX_CONNS, MAX_FLOWS)
    }
}

impl SameCall {
    pub(crate) fn new(conns: usize, flows: usize) -> SameCall {
        SameCall {
            shown: AgedMap::new(conns),
            rows: AgedMap::new(flows),
            writers: AgedMap::new(conns),
            unnamed: AgedMap::new(conns),
        }
    }

    /// The caller's reading `f` names its thread for a server row shown
    /// without it: that row's id and the thread, once.
    pub(crate) fn late_writer(&mut self, f: &Flow) -> Option<(u64, u64)> {
        let t = f.thread.filter(|_| f.direction == Direction::Outbound)?;
        let row = self.unnamed.remove(&conn(f.local, f.remote))?;
        Some((row, t))
    }

    fn remember(&mut self, key: Conn, s: Shown, now: Millis) {
        match self.shown.get_mut(&key, now) {
            Some(v) => {
                if v.iter().any(|x| x.id == s.id) {
                    return;
                }
                if v.len() >= PER_CONN {
                    v.remove(0);
                }
                v.push(s);
            }
            None => {
                self.shown.insert(key, vec![s], now);
            }
        }
    }

    /// Packet capture showed `f` on a connection the interposer has not
    /// (yet) reported.
    pub(crate) fn captured(&mut self, f: &Flow, now: Millis) {
        let s = Shown {
            id: f.id,
            kind: f.kind,
            captured: true,
            ts_ms: f.ts_ms,
        };
        self.remember(conn(f.local, f.remote), s, now);
    }

    /// The interposer's flow `f`, about to be shown; `other_end` is the
    /// pid of the watched process at the connection's other end, when the
    /// interposer runs there too. Returns the flow to emit (its id may be
    /// the row it takes over), or `None` when another row shows the call.
    pub(crate) fn in_process(
        &mut self,
        f: Flow,
        other_end: Option<u32>,
        now: Millis,
    ) -> Option<Flow> {
        let key = conn(f.local, f.remote);
        let server = f.direction == Direction::Inbound && other_end.is_some();
        let f = self.place(f, other_end, now)?;
        if server {
            // Shown without its caller's thread: named when that arrives
            // ([`SameCall::late_writer`]).
            if f.peer_thread.is_none() {
                self.unnamed.insert(key, f.id, now);
            } else {
                self.unnamed.remove(&key);
            }
        }
        Some(f)
    }

    fn place(&mut self, mut f: Flow, other_end: Option<u32>, now: Millis) -> Option<Flow> {
        let outbound = f.direction == Direction::Outbound;
        let key = conn(f.local, f.remote);
        if outbound && let Some(t) = f.thread {
            self.writers.insert(key, t, now);
        }
        if !outbound && other_end.is_some() {
            f.peer_thread = self.writers.get(&key, now).copied();
        }
        // Both ends watched: the server's end shows the call.
        if outbound && other_end.is_some() {
            return None;
        }
        if let Some(&(row, waited)) = self.rows.get(&f.id, now) {
            f.id = row;
            note_wait(&mut f, waited);
            return Some(f);
        }
        let own = f.id;
        let mut waited = None;
        if let Some(v) = self.shown.get_mut(&key, now) {
            // The oldest row of the same kind: exchanges on a connection
            // come in order. A client's row takes over only capture's.
            if let Some(i) = v
                .iter()
                .position(|s| s.kind == f.kind && (s.captured || !outbound))
            {
                let s = v.remove(i);
                f.id = s.id;
                // Capture saw the request arrive; the app read it later.
                waited = Some(f.ts_ms.saturating_sub(s.ts_ms)).filter(|w| *w >= WAITED_MS);
            }
            if v.is_empty() {
                self.shown.remove(&key);
            }
        }
        self.rows.insert(own, (f.id, waited), now);
        note_wait(&mut f, waited);
        if outbound {
            let s = Shown {
                id: f.id,
                kind: f.kind,
                captured: false,
                ts_ms: f.ts_ms,
            };
            self.remember(key, s, now);
        }
        Some(f)
    }

    /// Let go of what a day has not touched.
    pub(crate) fn sweep(&mut self, now: Millis) {
        self.shown.sweep(now);
        self.rows.sweep(now);
        self.writers.sweep(now);
        self.unnamed.sweep(now);
    }

    #[cfg(test)]
    fn sizes(&self) -> (usize, usize, usize, usize) {
        (
            self.shown.len(),
            self.rows.len(),
            self.writers.len(),
            self.unnamed.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aging::UNUSED_MS;

    fn flow(id: u64, local: &str, remote: &str, direction: Direction) -> Flow {
        Flow {
            id,
            local: local.parse().unwrap(),
            remote: remote.parse().unwrap(),
            direction,
            kind: FlowKind::Http,
            ..Flow::default()
        }
    }

    #[test]
    fn the_interposer_takes_over_capture_rows_in_order_and_only_of_its_kind() {
        let mut s = SameCall::default();
        let (srv, cli) = ("127.0.0.1:8000", "127.0.0.1:50000");
        s.captured(&flow(1, srv, cli, Direction::Inbound), 0);
        s.captured(&flow(2, srv, cli, Direction::Inbound), 0);
        // Seen twice (pending, then complete): remembered once.
        s.captured(&flow(2, srv, cli, Direction::Inbound), 0);
        let mut tcp = flow(3, srv, "127.0.0.1:50001", Direction::Inbound);
        tcp.kind = FlowKind::Tcp;
        s.captured(&tcp, 0);
        let first = s.in_process(flow(10, srv, cli, Direction::Inbound), None, 1);
        assert_eq!(first.map(|f| f.id), Some(1));
        // Its next update finds the same row.
        let again = s.in_process(flow(10, srv, cli, Direction::Inbound), None, 2);
        assert_eq!(again.map(|f| f.id), Some(1));
        let second = s.in_process(flow(11, srv, cli, Direction::Inbound), None, 3);
        assert_eq!(second.map(|f| f.id), Some(2));
        // Nothing left on that connection: a new exchange is its own row.
        let third = s.in_process(flow(12, srv, cli, Direction::Inbound), None, 4);
        assert_eq!(third.map(|f| f.id), Some(12));
        // Another connection's row is not taken; an HTTP flow does not
        // take over a TCP row.
        let other = s.in_process(
            flow(13, srv, "127.0.0.1:50001", Direction::Inbound),
            None,
            5,
        );
        assert_eq!(other.map(|f| f.id), Some(13));
    }

    #[test]
    fn a_request_that_waited_for_the_app_says_how_long() {
        let mut s = SameCall::default();
        let (srv, cli) = ("127.0.0.1:8000", "127.0.0.1:50000");
        let mut cap = flow(1, srv, cli, Direction::Inbound);
        cap.ts_ms = 1_000;
        s.captured(&cap, 0);
        let mut ip = flow(9, srv, cli, Direction::Inbound);
        ip.ts_ms = 1_300;
        let f = s.in_process(ip.clone(), None, 1).unwrap();
        assert_eq!(f.id, 1);
        let note = f.note.unwrap_or_default();
        assert!(note.contains("waited 300 ms"), "{note}");
        // And on every later update of the row.
        let again = s.in_process(ip, None, 2).unwrap();
        assert!(again.note.unwrap_or_default().contains("300 ms"));
    }

    #[test]
    fn a_call_between_watched_ends_is_the_servers_row() {
        let mut s = SameCall::default();
        let (srv, cli) = ("127.0.0.1:8000", "127.0.0.1:50000");
        // The client's flow before the server's end is known: shown.
        let out = s.in_process(flow(1, cli, srv, Direction::Outbound), None, 0);
        assert_eq!(out.map(|f| f.id), Some(1));
        // The server's flow takes that row over.
        let inb = s.in_process(flow(2, srv, cli, Direction::Inbound), Some(7), 1);
        assert_eq!(inb.map(|f| f.id), Some(1));
        // The client's later updates no longer show.
        assert!(
            s.in_process(flow(1, cli, srv, Direction::Outbound), Some(8), 2)
                .is_none()
        );
    }

    fn out_flow(from: &str, to: &str, thread: u64) -> Flow {
        let mut f = flow(1, from, to, Direction::Outbound);
        f.thread = Some(thread);
        f
    }

    /// The interposer reports a write after it returns, so the server can
    /// read (and its row show) before the caller's reading arrives: the
    /// caller's thread then names the row that was shown without it (the
    /// owner's `/flow/outer`, its call into the app "matched by time").
    #[test]
    fn a_callers_thread_known_late_names_the_servers_row() {
        let mut s = SameCall::default();
        let (srv, cli) = ("127.0.0.1:8000", "127.0.0.1:50000");
        let inb = s
            .in_process(flow(2, srv, cli, Direction::Inbound), Some(8), 0)
            .unwrap();
        assert_eq!(inb.peer_thread, None);
        assert_eq!(s.late_writer(&out_flow(cli, srv, 4242)), Some((2, 4242)));
        assert!(s.in_process(out_flow(cli, srv, 4242), Some(7), 1).is_none());
        // Once: the row says it from now on.
        assert_eq!(s.late_writer(&out_flow(cli, srv, 4242)), None);
        let again = s
            .in_process(flow(2, srv, cli, Direction::Inbound), Some(8), 3)
            .unwrap();
        assert_eq!(again.peer_thread, Some(4242));
    }

    #[test]
    fn the_servers_row_names_the_callers_thread() {
        let mut s = SameCall::default();
        let (srv, cli) = ("127.0.0.1:8000", "127.0.0.1:50000");
        let mut out = flow(1, cli, srv, Direction::Outbound);
        out.thread = Some(4242);
        assert!(s.in_process(out, Some(7), 0).is_none());
        let inb = s
            .in_process(flow(2, srv, cli, Direction::Inbound), Some(8), 1)
            .unwrap();
        assert_eq!(inb.peer_thread, Some(4242));
        assert_eq!(s.late_writer(&out_flow(cli, srv, 4242)), None);
        // A server whose caller is not watched: no caller's thread.
        let lone = s
            .in_process(flow(3, srv, "127.0.0.1:50001", Direction::Inbound), None, 2)
            .unwrap();
        assert_eq!(lone.peer_thread, None);
    }

    #[test]
    fn bounded_and_released_after_a_day() {
        let mut s = SameCall::new(4, 8);
        for i in 0..100u64 {
            let remote = format!("127.0.0.1:{}", 40_000 + i);
            s.captured(&flow(i, "127.0.0.1:8000", &remote, Direction::Inbound), i);
            s.in_process(
                flow(1000 + i, "127.0.0.1:9000", &remote, Direction::Inbound),
                None,
                i,
            );
            let mut out = flow(5000 + i, &remote, "127.0.0.1:9001", Direction::Outbound);
            out.thread = Some(i + 1);
            s.in_process(out, Some(1), i);
            // A server row shown before its caller's thread was known.
            s.in_process(
                flow(9000 + i, "127.0.0.1:9002", &remote, Direction::Inbound),
                Some(2),
                i,
            );
        }
        let (conns, flows, writers, unnamed) = s.sizes();
        assert!(
            conns <= 4 && flows <= 8 && writers <= 4 && unnamed <= 4,
            "{conns} {flows} {writers} {unnamed}"
        );
        // Many keep-alive exchanges on one connection: at most PER_CONN.
        let mut one = SameCall::default();
        for i in 0..100u64 {
            one.captured(
                &flow(i, "127.0.0.1:8000", "127.0.0.1:1", Direction::Inbound),
                0,
            );
        }
        assert!(
            one.shown
                .peek(&conn(
                    "127.0.0.1:8000".parse().unwrap(),
                    "127.0.0.1:1".parse().unwrap()
                ))
                .unwrap()
                .len()
                <= PER_CONN
        );
        s.sweep(100 + UNUSED_MS);
        assert_eq!(s.sizes(), (0, 0, 0, 0));
    }
}
