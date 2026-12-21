//! Replay capture files through the same loop live capture uses
//! (libpcap reads files without privileges): the frames go through
//! libpcap, the pipeline, attribution by the connection tracker and the
//! session hub, and come out as events.

use std::sync::mpsc::Receiver;

use super::*;
use crate::caps::capabilities;
use crate::event::{Envelope, SessionInfo};
use crate::model::{ConnState, Direction, FlowKind, HostSource, ProcessInfo};
use crate::net::packet::TcpFlags;
use crate::net::packet::build::{self, ACK, FIN, SYN, SYN_ACK};

const REQUEST: &[u8] = include_bytes!("../../../tests/fixtures/http_request.bin");
const RESPONSE: &[u8] = include_bytes!("../../../tests/fixtures/http_response.bin");
const HELLO: &[u8] = include_bytes!("../../../tests/fixtures/tls_clienthello.bin");

const PID: u32 = 4242;

/// Write a classic (libpcap 2.4) capture file.
fn write_pcap(path: &std::path::Path, linktype: u32, frames: &[(u64, Vec<u8>)]) {
    let mut b = Vec::new();
    b.extend_from_slice(&0xa1b2_c3d4u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&0i32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&65_535u32.to_le_bytes());
    b.extend_from_slice(&linktype.to_le_bytes());
    for (ts_ms, f) in frames {
        b.extend_from_slice(&((ts_ms / 1000) as u32).to_le_bytes());
        b.extend_from_slice(&(((ts_ms % 1000) * 1000) as u32).to_le_bytes());
        b.extend_from_slice(&(f.len() as u32).to_le_bytes());
        b.extend_from_slice(&(f.len() as u32).to_le_bytes());
        b.extend_from_slice(f);
    }
    std::fs::write(path, b).unwrap();
}

fn hub() -> Arc<Hub> {
    let info = SessionInfo {
        session: "test".into(),
        process: ProcessInfo {
            pid: PID,
            name: "server".into(),
            command: "server".into(),
            path: None,
        },
        launched: false,
        capabilities: capabilities(),
        earwig_version: "test".into(),
    };
    Arc::new(Hub::new(info, 100, 100, 100))
}

fn sock(local: &str, remote: &str, state: ConnState) -> NettopSocket {
    NettopSocket {
        pid: PID,
        protocol: Protocol::Tcp,
        local: local.parse().unwrap(),
        remote: remote.parse().unwrap(),
        state,
        bytes_in: None,
        bytes_out: None,
    }
}

struct Tcp {
    c: SocketAddr,
    s: SocketAddr,
    cseq: u32,
    sseq: u32,
}

impl Tcp {
    fn seg(&mut self, from_client: bool, flags: TcpFlags, data: &[u8]) -> Vec<u8> {
        let (src, dst, seq) = if from_client {
            (self.c, self.s, &mut self.cseq)
        } else {
            (self.s, self.c, &mut self.sseq)
        };
        let f = build::tcp(src, dst, *seq, flags, data);
        *seq = seq.wrapping_add(data.len() as u32 + u32::from(flags.syn || flags.fin));
        f
    }
}

fn replay(
    path: &std::path::Path,
    hub: &Arc<Hub>,
    tracker: &Arc<Mutex<Tracker>>,
    lookup: Lookup,
) -> Vec<Envelope> {
    let rx: Receiver<Envelope> = hub.subscribe();
    let mut cap = pcap::Capture::from_file(path).expect("libpcap opens the file");
    let pipeline = Mutex::new(Pipeline::new(Some(Arc::new(AwsRanges::embedded()))));
    let mut attr = LiveAttr::new(Arc::clone(hub), Arc::clone(tracker), lookup, false);
    pump(&mut cap, &pipeline, &mut attr, hub, tracker, &|| false).expect("replay");
    let outputs = {
        let mut p = lock(&pipeline);
        p.finish(now_ms());
        p.drain()
    };
    apply(hub, tracker, outputs);
    rx.try_iter().collect()
}

#[test]
fn replayed_loopback_capture_shows_a_short_connection_and_decoded_http() {
    let dir = std::env::temp_dir().join(format!("earwig-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("lo0.pcap");
    let mut t = Tcp {
        c: "127.0.0.1:61000".parse().unwrap(),
        s: "127.0.0.1:8000".parse().unwrap(),
        cseq: 7000,
        sseq: 9000,
    };
    let (head, body) = RESPONSE.split_at(RESPONSE.len() - 26);
    let frames: Vec<Vec<u8>> = vec![
        t.seg(true, SYN, b""),
        t.seg(false, SYN_ACK, b""),
        t.seg(true, ACK, b""),
        t.seg(true, ACK, REQUEST),
        t.seg(false, ACK, head),
        t.seg(false, ACK, body),
        t.seg(false, FIN, b""),
        t.seg(true, FIN, b""),
    ];
    // The whole exchange takes 9 ms: far shorter than the 500 ms poll.
    let base = 1_766_000_000_000u64;
    let frames: Vec<(u64, Vec<u8>)> = frames
        .into_iter()
        .enumerate()
        .map(|(i, f)| (base + i as u64, build::null(&f)))
        .collect();
    write_pcap(&path, 0, &frames); // DLT_NULL, like lo0

    let hub = hub();
    let tracker = Arc::new(Mutex::new(Tracker::new(None)));
    // The last poll saw only the listening socket.
    lock(&tracker).update(
        &[sock("0.0.0.0:8000", "0.0.0.0:0", ConnState::Listen)],
        base - 100,
        |_| None,
        |_| "server".into(),
    );
    let events = replay(&path, &hub, &tracker, Box::new(|_| Vec::new()));

    let conns: Vec<&Connection> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Connection(c) => Some(c),
            _ => None,
        })
        .collect();
    let first = conns.first().expect("connection event");
    assert_eq!(first.direction, Direction::Inbound);
    assert_eq!(first.local.port(), 8000);
    assert_eq!(first.first_seen_ms, base);
    let last = conns.last().unwrap();
    assert_eq!(last.id, first.id);
    assert_eq!(last.state, ConnState::Closed);
    assert_eq!(last.bytes_in, Some(REQUEST.len() as u64));
    assert_eq!(last.bytes_out, Some(RESPONSE.len() as u64));

    let flows: Vec<&crate::model::Flow> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Flow(f) => Some(&**f),
            _ => None,
        })
        .collect();
    let f = flows.last().expect("flow event");
    assert_eq!(f.connection_id, Some(first.id));
    assert_eq!(f.kind, FlowKind::Http);
    assert_eq!(
        f.http.as_ref().unwrap().path.as_deref(),
        Some("/hello.txt?x=1")
    );
    let resp = f.response.as_ref().unwrap();
    assert_eq!(resp.status, Some(200));
    assert_eq!(
        resp.body_preview.as_deref(),
        Some("hello from earwig fixture\n")
    );
    assert_eq!(
        f.duration_ms(0),
        2,
        "request at +3 ms, response done at +5 ms"
    );
    // The connection event comes before its flow.
    let ci = events
        .iter()
        .position(|e| matches!(e.event, Event::Connection(_)))
        .unwrap();
    let fi = events
        .iter()
        .position(|e| matches!(e.event, Event::Flow(_)))
        .unwrap();
    assert!(ci < fi);
    // And everything survives the JSON stream.
    for e in &events {
        assert_eq!(&Envelope::from_json_line(&e.to_json_line()).unwrap(), e);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A request sent to earwig's tap reaches the app over the tap's own
/// connection, which capture sees too (it ends at the app's listening
/// port). The tap's row has the real client; capture's would be a second
/// row for the same call (measured with uvicorn and `earwig stream
/// --tap`: two rows per request in 0.8.0).
#[test]
fn a_request_through_the_tap_is_not_captured_again() {
    let dir = std::env::temp_dir().join(format!("earwig-replay-tap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("lo0.pcap");
    let tap_end: SocketAddr = "127.0.0.1:61001".parse().unwrap();
    let mut t = Tcp {
        c: tap_end,
        s: "127.0.0.1:8000".parse().unwrap(),
        cseq: 7000,
        sseq: 9000,
    };
    let frames: Vec<(u64, Vec<u8>)> = [
        t.seg(true, SYN, b""),
        t.seg(false, SYN_ACK, b""),
        t.seg(true, ACK, b""),
        t.seg(true, ACK, REQUEST),
        t.seg(false, ACK, RESPONSE),
        t.seg(false, FIN, b""),
        t.seg(true, FIN, b""),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, f)| (1_766_000_000_000 + i as u64, build::null(&f)))
    .collect();
    write_pcap(&path, 0, &frames);
    let hub = hub();
    hub.tap_clients
        .lock()
        .unwrap()
        .insert(tap_end, (), crate::model::now_ms());
    let tracker = Arc::new(Mutex::new(Tracker::new(None)));
    lock(&tracker).update(
        &[sock("0.0.0.0:8000", "0.0.0.0:0", ConnState::Listen)],
        1_766_000_000_000 - 100,
        |_| None,
        |_| "server".into(),
    );
    let events = replay(&path, &hub, &tracker, Box::new(|_| Vec::new()));
    let flows = events
        .iter()
        .filter(|e| matches!(e.event, Event::Flow(_)))
        .count();
    assert_eq!(flows, 0, "the tap shows this request: {events:#?}");
    // The connection itself is still a row of Connections.
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.event, Event::Connection(c) if c.remote == tap_end))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replayed_ethernet_capture_names_tls_by_dns_then_sni() {
    let dir = std::env::temp_dir().join(format!("earwig-replay-en-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("en0.pcap");
    let local = "192.168.1.20:52000";
    let remote = "52.218.130.5:443";
    let dns = crate::net::dns::fixtures::response(
        3,
        "s3.us-west-2.amazonaws.com",
        "s3-r-w.us-west-2.amazonaws.com",
        &[[52, 218, 130, 5]],
    );
    let mut t = Tcp {
        c: local.parse().unwrap(),
        s: remote.parse().unwrap(),
        cseq: 1,
        sseq: 1,
    };
    let base = 1_766_000_000_000u64;
    let frames: Vec<(u64, Vec<u8>)> = vec![
        build::udp(
            "192.168.1.1:53".parse().unwrap(),
            "192.168.1.20:61000".parse().unwrap(),
            &dns,
        ),
        t.seg(true, SYN, b""),
        t.seg(false, SYN_ACK, b""),
        t.seg(true, ACK, HELLO),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, f)| (base + i as u64 * 20, build::ether(&f)))
    .collect();
    write_pcap(&path, 1, &frames); // DLT_EN10MB

    let hub = hub();
    let tracker = Arc::new(Mutex::new(Tracker::new(Some(Arc::new(
        AwsRanges::embedded(),
    )))));
    // The connection opens between polls: the SYN triggers a lookup,
    // which finds the socket.
    let found = sock(local, remote, ConnState::SynSent);
    let events = replay(
        &path,
        &hub,
        &tracker,
        Box::new(move |pids| {
            assert_eq!(pids, &[PID]);
            vec![found.clone()]
        }),
    );
    let conns: Vec<&Connection> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Connection(c) => Some(c),
            _ => None,
        })
        .collect();
    let first = conns.first().expect("connection from the lookup");
    assert_eq!(first.direction, Direction::Outbound);
    assert_eq!(first.host.as_deref(), Some("s3.us-west-2.amazonaws.com"));
    assert_eq!(first.host_source, Some(HostSource::Dns));
    assert_eq!(
        first.service.as_ref().unwrap().label(),
        "AWS S3 (us-west-2)"
    );
    assert!(
        conns.iter().any(|c| c.host_source == Some(HostSource::Sni)),
        "SNI upgrades the name's source"
    );
    let tls = events
        .iter()
        .find_map(|e| match &e.event {
            Event::Flow(f) if f.kind == FlowKind::Tls && f.sni.is_some() => Some(&**f),
            _ => None,
        })
        .expect("TLS flow");
    assert_eq!(tls.sni.as_deref(), Some("s3.us-west-2.amazonaws.com"));
    assert_eq!(tls.connection_id, Some(first.id));
    assert_eq!(tls.service.as_ref().unwrap().label(), "AWS S3 (us-west-2)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replayed_h2c_grpc_and_http2_flows_come_out_as_events() {
    use crate::net::grpc::build as gb;
    use crate::net::h2::build as h2b;
    use crate::net::protobuf::encode as pb;

    let dir = std::env::temp_dir().join(format!("earwig-replay-h2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("lo0-h2.pcap");
    let mut t = Tcp {
        c: "127.0.0.1:61500".parse().unwrap(),
        s: "127.0.0.1:50051".parse().unwrap(),
        cseq: 100,
        sseq: 200,
    };
    let mut msg = Vec::new();
    pb::bytes(&mut msg, 1, b"replay");
    let mut cl = h2b::PREFACE.to_vec();
    cl.extend(h2b::settings());
    cl.extend(h2b::headers(
        1,
        &[
            (":method", "POST"),
            (":scheme", "http"),
            (":path", "/demo.Echo/Say"),
            (":authority", "localhost:50051"),
            ("content-type", "application/grpc+proto"),
        ],
        false,
    ));
    cl.extend(h2b::data(1, &gb::message(&msg, false), true));
    cl.extend(h2b::headers(
        3,
        &[
            (":method", "GET"),
            (":scheme", "http"),
            (":path", "/healthz"),
            (":authority", "localhost:50051"),
        ],
        true,
    ));
    let mut sv = h2b::settings();
    sv.extend(h2b::headers(
        3,
        &[(":status", "200"), ("content-type", "text/plain")],
        false,
    ));
    sv.extend(h2b::data(3, b"ok", true));
    sv.extend(h2b::headers(
        1,
        &[(":status", "200"), ("content-type", "application/grpc")],
        false,
    ));
    sv.extend(h2b::data(1, &gb::message(&msg, false), false));
    sv.extend(h2b::headers(1, &[("grpc-status", "0")], true));
    let (sv1, sv2) = sv.split_at(sv.len() / 2);
    let frames: Vec<Vec<u8>> = vec![
        t.seg(true, SYN, b""),
        t.seg(false, SYN_ACK, b""),
        t.seg(true, ACK, b""),
        t.seg(true, ACK, &cl),
        t.seg(false, ACK, sv1),
        t.seg(false, ACK, sv2),
        t.seg(false, FIN, b""),
        t.seg(true, FIN, b""),
    ];
    let base = 1_766_000_100_000u64;
    let frames: Vec<(u64, Vec<u8>)> = frames
        .into_iter()
        .enumerate()
        .map(|(i, f)| (base + i as u64, build::null(&f)))
        .collect();
    write_pcap(&path, 0, &frames);

    let hub = hub();
    let tracker = Arc::new(Mutex::new(Tracker::new(None)));
    lock(&tracker).update(
        &[sock("0.0.0.0:50051", "0.0.0.0:0", ConnState::Listen)],
        base - 100,
        |_| None,
        |_| "server".into(),
    );
    let events = replay(&path, &hub, &tracker, Box::new(|_| Vec::new()));
    let mut last: std::collections::BTreeMap<u64, crate::model::Flow> = Default::default();
    for e in &events {
        if let Event::Flow(f) = &e.event {
            last.insert(f.id, (**f).clone());
        }
        assert_eq!(&Envelope::from_json_line(&e.to_json_line()).unwrap(), e);
    }
    let flows: Vec<_> = last.values().collect();
    assert_eq!(flows.len(), 2, "{flows:#?}");
    let g = flows
        .iter()
        .find(|f| f.kind == FlowKind::Grpc)
        .expect("gRPC flow");
    let call = g.grpc.as_ref().unwrap();
    assert_eq!(
        (call.service.as_str(), call.method.as_str(), call.status),
        ("demo.Echo", "Say", Some(0))
    );
    assert_eq!(call.requests[0].fields[0].value, "\"replay\"");
    assert_eq!(g.stream_id, Some(1));
    let h = flows
        .iter()
        .find(|f| f.kind == FlowKind::Http2)
        .expect("HTTP/2 flow");
    assert_eq!(h.stream_id, Some(3));
    assert_eq!(
        h.response.as_ref().unwrap().body_preview.as_deref(),
        Some("ok")
    );
    // Both streams belong to the one connection.
    assert!(g.connection_id.is_some());
    assert_eq!(g.connection_id, h.connection_id);
    let _ = std::fs::remove_dir_all(&dir);
}
