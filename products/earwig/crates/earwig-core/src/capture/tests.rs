//! Pipeline tests: frames built from real payloads (curl's request,
//! Python http.server's response, curl's TLS ClientHello, a resolver's
//! DNS answer) and handcrafted ones, with a fake attribution.

use super::*;
use crate::net::packet::TcpFlags;
use crate::net::packet::build::{self, ACK, FIN, RST, SYN, SYN_ACK};
use std::sync::atomic::AtomicU64;

const REQUEST: &[u8] = include_bytes!("../../tests/fixtures/http_request.bin");
const RESPONSE: &[u8] = include_bytes!("../../tests/fixtures/http_response.bin");
const HELLO: &[u8] = include_bytes!("../../tests/fixtures/tls_clienthello.bin");
const DNS: &[u8] = include_bytes!("../../tests/fixtures/dns_sts_a.bin");

fn sa(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

/// Attribution by a fixed list of sockets plus listening ports.
#[derive(Default)]
struct Fake {
    pid: u32,
    listen: Vec<u16>,
    sockets: Vec<(SocketAddr, SocketAddr)>,
    next_id: u64,
    calls: usize,
}

impl Attribute for Fake {
    fn attribute(
        &mut self,
        _p: Protocol,
        src: SocketAddr,
        dst: SocketAddr,
        _opening: bool,
        _ts: Millis,
    ) -> Option<Owner> {
        self.calls += 1;
        for (l, r) in [(src, dst), (dst, src)] {
            if self.sockets.contains(&(l, r)) {
                self.next_id += 1;
                return Some(Owner {
                    pid: self.pid,
                    connection_id: Some(self.next_id),
                    local: l,
                    remote: r,
                    direction: Direction::Outbound,
                    host: None,
                });
            }
        }
        if self.listen.contains(&dst.port()) {
            self.next_id += 1;
            return Some(Owner {
                pid: self.pid,
                connection_id: Some(self.next_id),
                local: dst,
                remote: src,
                direction: Direction::Inbound,
                host: None,
            });
        }
        None
    }
}

/// One TCP conversation, producing loopback or Ethernet frames.
struct Conv {
    client: SocketAddr,
    server: SocketAddr,
    cseq: u32,
    sseq: u32,
    ether: bool,
}

impl Conv {
    fn new(client: &str, server: &str) -> Conv {
        Conv {
            client: sa(client),
            server: sa(server),
            cseq: 1000,
            sseq: 50_000,
            ether: false,
        }
    }

    fn frame(&self, from_client: bool, seq: u32, flags: TcpFlags, data: &[u8]) -> Vec<u8> {
        let (s, d) = if from_client {
            (self.client, self.server)
        } else {
            (self.server, self.client)
        };
        let ip = build::tcp(s, d, seq, flags, data);
        if self.ether {
            build::ether(&ip)
        } else {
            build::null(&ip)
        }
    }

    fn handshake(&mut self) -> Vec<Vec<u8>> {
        let f = vec![
            self.frame(true, self.cseq, SYN, b""),
            self.frame(false, self.sseq, SYN_ACK, b""),
            self.frame(true, self.cseq + 1, ACK, b""),
        ];
        self.cseq += 1;
        self.sseq += 1;
        f
    }

    fn send(&mut self, from_client: bool, data: &[u8]) -> Vec<u8> {
        let seq = if from_client { self.cseq } else { self.sseq };
        let f = self.frame(from_client, seq, ACK, data);
        if from_client {
            self.cseq += data.len() as u32;
        } else {
            self.sseq += data.len() as u32;
        }
        f
    }

    fn close(&mut self) -> Vec<Vec<u8>> {
        vec![
            self.frame(true, self.cseq, FIN, b""),
            self.frame(false, self.sseq, FIN, b""),
        ]
    }
}

fn link(c: &Conv) -> LinkType {
    if c.ether {
        LinkType::Ethernet
    } else {
        LinkType::Null
    }
}

fn run(p: &mut Pipeline, attr: &mut Fake, frames: &[Vec<u8>], l: LinkType) -> Vec<Output> {
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        p.packet(1_000 + i as u64 * 10, l, f, attr);
        out.extend(p.drain());
    }
    out
}

fn flows(out: &[Output]) -> Vec<&Flow> {
    out.iter()
        .filter_map(|o| match o {
            Output::Flow(f) => Some(&**f),
            _ => None,
        })
        .collect()
}

/// The last version of each flow id.
fn final_flows(out: &[Output]) -> Vec<Flow> {
    let mut by_id: Vec<Flow> = Vec::new();
    for f in flows(out) {
        match by_id.iter_mut().find(|x| x.id == f.id) {
            Some(x) => *x = f.clone(),
            None => by_id.push(f.clone()),
        }
    }
    by_id
}

#[test]
fn short_inbound_http_exchange_on_loopback() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 42,
        listen: vec![8000],
        ..Default::default()
    };
    let mut c = Conv::new("127.0.0.1:61000", "127.0.0.1:8000");
    let mut frames = c.handshake();
    frames.push(c.send(true, REQUEST));
    let (head, body) = RESPONSE.split_at(RESPONSE.len() - 26);
    frames.push(c.send(false, head));
    frames.push(c.send(false, body));
    frames.extend(c.close());
    let out = run(&mut p, &mut attr, &frames, link(&c));

    let fl = final_flows(&out);
    assert_eq!(fl.len(), 1, "{out:#?}");
    let f = &fl[0];
    assert_eq!(f.kind, FlowKind::Http);
    assert_eq!(f.direction, Direction::Inbound);
    assert_eq!(f.local, sa("127.0.0.1:8000"));
    assert_eq!(f.connection_id, Some(1));
    assert_eq!(f.pid, Some(42));
    let req = f.http.as_ref().unwrap();
    assert_eq!(req.method.as_deref(), Some("GET"));
    assert_eq!(req.path.as_deref(), Some("/hello.txt?x=1"));
    assert_eq!(req.header("user-agent"), Some("curl/8.7.1"));
    assert!(req.complete);
    let resp = f.response.as_ref().unwrap();
    assert_eq!(resp.status, Some(200));
    assert_eq!(resp.version, "HTTP/1.0");
    assert_eq!(resp.body_len, Some(26));
    assert_eq!(
        resp.body_preview.as_deref(),
        Some("hello from earwig fixture\n")
    );
    // Inbound: the request was received, the response sent.
    assert_eq!(f.bytes_in, REQUEST.len() as u64);
    assert_eq!(f.bytes_out, RESPONSE.len() as u64);
    // Request at frame 3 (t=1030), response done at frame 5 (t=1050).
    assert_eq!((f.ts_ms, f.end_ms), (1030, Some(1050)));
    // The request head was sent as soon as it was decoded.
    assert!(flows(&out)[0].response.is_none());
    // The connection was reported closed with byte counts.
    let closed = out.iter().find_map(|o| match o {
        Output::ConnUpdate {
            state: ConnState::Closed,
            bytes_in,
            bytes_out,
            ..
        } => Some((*bytes_in, *bytes_out)),
        _ => None,
    });
    assert_eq!(closed, Some((REQUEST.len() as u64, RESPONSE.len() as u64)));
    assert!(p.tcp.is_empty(), "closed connections are forgotten");
}

#[test]
fn dns_then_outbound_tls_is_named_by_sni_and_classified() {
    let ranges = Arc::new(AwsRanges::parse("@S3 us-west-2\n52.218.128.0/17\n"));
    let mut p = Pipeline::new(Some(ranges));
    let local = "192.168.1.20:52000";
    let remote = "52.218.130.5:443";
    let mut attr = Fake {
        pid: 7,
        sockets: vec![(sa(local), sa(remote))],
        ..Default::default()
    };
    // The resolver's answer (sniffed whoever asked).
    let dns_frame = build::ether(&build::udp(
        sa("100.100.100.100:53"),
        sa("192.168.1.20:61234"),
        DNS,
    ));
    let mut c = Conv::new(local, remote);
    c.ether = true;
    let mut frames = vec![dns_frame];
    frames.extend(c.handshake());
    // ClientHello split over two segments.
    let (a, b) = HELLO.split_at(60);
    frames.push(c.send(true, a));
    frames.push(c.send(true, b));
    frames.push(c.send(false, &[0x16, 0x03, 0x03, 0x00, 0x02, 0x02, 0x00]));
    let out = run(&mut p, &mut attr, &frames, LinkType::Ethernet);

    assert!(out.contains(&Output::DnsName {
        ip: "44.216.186.230".parse().unwrap(),
        name: "sts.us-east-1.amazonaws.com".into()
    }));
    assert!(out.contains(&Output::ConnHost {
        connection_id: 1,
        name: "s3.us-west-2.amazonaws.com".into(),
        source: HostSource::Sni,
    }));
    let f = flows(&out)
        .into_iter()
        .find(|f| f.sni.is_some())
        .expect("TLS flow with SNI");
    assert_eq!(f.kind, FlowKind::Tls);
    assert_eq!(f.host.as_deref(), Some("s3.us-west-2.amazonaws.com"));
    assert_eq!(
        f.service.as_ref().map(|s| s.label()).as_deref(),
        Some("AWS S3 (us-west-2)")
    );
    assert_eq!(f.alpn, vec!["h2".to_string(), "http/1.1".to_string()]);
    // Byte counts reach the flow on the next update.
    p.tick(10_000);
    let fl = final_flows(&p.drain());
    assert_eq!(fl[0].bytes_out, HELLO.len() as u64);
    assert_eq!(fl[0].bytes_in, 7);
}

#[test]
fn reordered_and_duplicated_segments_decode_once() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        listen: vec![8000],
        ..Default::default()
    };
    let mut c = Conv::new("127.0.0.1:61001", "127.0.0.1:8000");
    let mut frames = c.handshake();
    let (r1, rest) = REQUEST.split_at(10);
    let (r2, r3) = rest.split_at(20);
    let f1 = c.send(true, r1);
    let f2 = c.send(true, r2);
    let f3 = c.send(true, r3);
    frames.extend([f3.clone(), f1.clone(), f1, f2.clone(), f2, f3]);
    frames.push(c.send(false, RESPONSE));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    assert_eq!(fl.len(), 1, "{fl:#?}");
    assert_eq!(
        fl[0].http.as_ref().unwrap().path.as_deref(),
        Some("/hello.txt?x=1")
    );
    assert_eq!(fl[0].response.as_ref().unwrap().status, Some(200));
    assert_eq!(fl[0].bytes_in, REQUEST.len() as u64);
}

#[test]
fn pipelined_keep_alive_requests_match_their_responses() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        listen: vec![8080],
        ..Default::default()
    };
    let mut c = Conv::new("[::1]:61002", "[::1]:8080");
    let mut frames = c.handshake();
    frames.push(c.send(
        true,
        b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nHEAD /b HTTP/1.1\r\nHost: x\r\n\r\n",
    ));
    frames.push(c.send(
        false,
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\nHTTP/1.1 404 Not Found\r\nContent-Length: 99\r\n\r\n",
    ));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    let got: Vec<(String, Option<u16>, Option<u64>)> = fl
        .iter()
        .map(|f| {
            (
                f.http.as_ref().unwrap().path.clone().unwrap(),
                f.response.as_ref().and_then(|r| r.status),
                f.response.as_ref().and_then(|r| r.body_len),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("/a".into(), Some(200), Some(3)),
            ("/b".into(), Some(404), Some(0)),
        ]
    );
}

#[test]
fn lost_segment_in_a_head_stops_decoding_with_a_note() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        listen: vec![8000],
        ..Default::default()
    };
    let mut c = Conv::new("127.0.0.1:61003", "127.0.0.1:8000");
    let mut frames = c.handshake();
    frames.push(c.send(true, b"GET /x HTTP/1.1\r\nHo"));
    let _lost = c.send(true, b"st: example\r\n");
    frames.push(c.send(true, b"Accept: */*\r\n\r\n"));
    frames.push(c.send(false, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"));
    frames.extend(c.close());
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    // The response is decoded on its own; the request side gave up, and
    // the rest of the connection is a TCP flow with a note.
    assert!(
        fl.iter()
            .any(|f| f.kind == FlowKind::Tcp
                && f.note.as_deref().is_some_and(|n| n.contains("stopped"))),
        "{fl:#?}"
    );
    let closed = out.iter().any(|o| {
        matches!(
            o,
            Output::ConnUpdate {
                state: ConnState::Closed,
                ..
            }
        )
    });
    assert!(closed);
}

#[test]
fn opaque_tcp_gets_a_preview_and_reset_closes() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        sockets: vec![(sa("10.0.0.2:50001"), sa("10.0.0.9:5432"))],
        ..Default::default()
    };
    let mut c = Conv::new("10.0.0.2:50001", "10.0.0.9:5432");
    let mut frames = c.handshake();
    frames.push(c.send(true, b"\x00\x00\x00\x08\x04\xd2\x16\x2f"));
    frames.push(c.frame(false, c.sseq, RST, b""));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    assert_eq!(fl.len(), 1);
    assert_eq!(fl[0].kind, FlowKind::Tcp);
    assert!(fl[0].preview.is_some());
    assert_eq!(fl[0].end_ms, Some(1040));
    assert_eq!(fl[0].service.as_ref().unwrap().name, "Postgres");
}

#[test]
fn unattributed_traffic_is_ignored_cheaply() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake::default();
    let mut c = Conv::new("10.0.0.2:40000", "1.2.3.4:443");
    let mut frames = c.handshake();
    for _ in 0..100 {
        frames.push(c.send(true, b"data"));
    }
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    assert!(out.is_empty());
    // SYN, then the first data packet; the rest hit the ignore list.
    assert!(attr.calls <= 3, "{} lookups", attr.calls);
    assert!(p.tcp.is_empty());
}

#[test]
fn tables_stay_bounded_and_garbage_never_panics() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        listen: vec![8000],
        ..Default::default()
    };
    for i in 0..(MAX_CONNS + 500) {
        let port = 10_000 + (i % 50_000) as u16;
        let ip = format!("127.0.{}.{}:{port}", (i / 250) % 250, i % 250 + 1);
        let c = Conv::new(&ip, "127.0.0.1:8000");
        let f = c.frame(true, 1, SYN, b"");
        p.packet(i as u64, LinkType::Null, &f, &mut attr);
        p.drain();
        assert!(p.tcp.len() <= MAX_CONNS);
    }
    // Arbitrary bytes, every link type.
    let mut x: u32 = 12345;
    for _ in 0..2000 {
        let len = (x % 200) as usize;
        let mut f = Vec::with_capacity(len);
        for _ in 0..len {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            f.push((x >> 16) as u8);
        }
        for l in [
            LinkType::Null,
            LinkType::Ethernet,
            LinkType::Raw,
            LinkType::Loop,
        ] {
            p.packet(5, l, &f, &mut attr);
        }
    }
    p.finish(10);
    let _ = p.drain();
    assert!(p.tcp.is_empty());
}

#[test]
fn http_host_header_names_outbound_connections() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        sockets: vec![(sa("10.0.0.2:50002"), sa("93.184.215.14:80"))],
        ..Default::default()
    };
    let mut c = Conv::new("10.0.0.2:50002", "93.184.215.14:80");
    let mut frames = c.handshake();
    frames.push(c.send(
        true,
        b"POST /v1/things HTTP/1.1\r\nHost: api.example.com:80\r\nContent-Length: 4\r\n\r\nbody",
    ));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    assert!(out.contains(&Output::ConnHost {
        connection_id: 1,
        name: "api.example.com".into(),
        source: HostSource::HttpHost
    }));
    let f = &final_flows(&out)[0];
    assert_eq!(f.host.as_deref(), Some("api.example.com"));
    assert_eq!(f.direction, Direction::Outbound);
}

// ---- HTTP/2, gRPC, redaction ------------------------------------------

use crate::net::grpc::build as grpc_build;
use crate::net::h2::build as h2b;
use crate::net::protobuf::encode as pb;

fn grpc_client(c: &mut Conv) -> Vec<Vec<u8>> {
    // HelloRequest { name: "earwig" } split across two DATA frames.
    let mut msg = Vec::new();
    pb::bytes(&mut msg, 1, b"earwig");
    let framed = grpc_build::message(&msg, false);
    let (a, b) = framed.split_at(3);
    let mut first = h2b::PREFACE.to_vec();
    first.extend(h2b::settings());
    first.extend(h2b::headers(
        1,
        &[
            (":method", "POST"),
            (":scheme", "http"),
            (":path", "/helloworld.Greeter/SayHello"),
            (":authority", "greeter.internal:50051"),
            ("content-type", "application/grpc"),
            ("te", "trailers"),
            ("authorization", "Bearer s3cr3t-token"),
        ],
        false,
    ));
    first.extend(h2b::data(1, a, false));
    vec![c.send(true, &first), c.send(true, &h2b::data(1, b, true))]
}

fn grpc_server(c: &mut Conv) -> Vec<Vec<u8>> {
    let mut reply = Vec::new();
    pb::bytes(&mut reply, 1, b"Hello earwig");
    let mut bytes = h2b::settings();
    bytes.extend(h2b::settings_ack());
    bytes.extend(h2b::headers(
        1,
        &[(":status", "200"), ("content-type", "application/grpc")],
        false,
    ));
    bytes.extend(h2b::data(1, &grpc_build::message(&reply, false), false));
    bytes.extend(h2b::headers(
        1,
        &[
            ("grpc-status", "5"),
            ("grpc-message", "no%20such%20greeting"),
        ],
        true,
    ));
    vec![c.send(false, &bytes)]
}

#[test]
fn h2c_grpc_call_is_one_flow_with_messages_status_and_redacted_auth() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 9,
        sockets: vec![(sa("10.0.0.2:50100"), sa("10.0.0.7:50051"))],
        ..Default::default()
    };
    let mut c = Conv::new("10.0.0.2:50100", "10.0.0.7:50051");
    let mut frames = c.handshake();
    frames.extend(grpc_client(&mut c));
    frames.extend(grpc_server(&mut c));
    frames.extend(c.close());
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    assert_eq!(fl.len(), 1, "{fl:#?}");
    let f = &fl[0];
    assert_eq!(f.kind, FlowKind::Grpc);
    assert_eq!(f.stream_id, Some(1));
    assert_eq!(f.connection_id, Some(1));
    assert_eq!(f.host.as_deref(), Some("greeter.internal"));
    let req = f.http.as_ref().unwrap();
    assert_eq!(req.version, "HTTP/2");
    assert_eq!(req.method.as_deref(), Some("POST"));
    assert_eq!(
        req.header("authorization"),
        Some("Bearer [redacted, 12 chars]")
    );
    assert!(req.redacted);
    let g = f.grpc.as_ref().unwrap();
    assert_eq!(
        (g.service.as_str(), g.method.as_str()),
        ("helloworld.Greeter", "SayHello")
    );
    assert_eq!((g.request_count, g.response_count), (1, 1));
    assert_eq!(g.requests[0].fields[0].value, "\"earwig\"");
    assert_eq!(g.responses[0].fields[0].value, "\"Hello earwig\"");
    assert_eq!(g.status, Some(5));
    assert_eq!(g.message.as_deref(), Some("no such greeting"));
    assert_eq!(f.response.as_ref().unwrap().trailers[0].0, "grpc-status");
    assert!(f.end_ms.is_some());
    assert!(f.bytes_out > 0 && f.bytes_in > 0);
    assert!(out.contains(&Output::ConnHost {
        connection_id: 1,
        name: "greeter.internal".into(),
        source: HostSource::HttpHost
    }));
}

#[test]
fn h2c_prior_knowledge_multiplexed_and_upgrade_from_http1() {
    // Prior knowledge: two streams interleaved, one flow each.
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        listen: vec![8080],
        ..Default::default()
    };
    let mut c = Conv::new("127.0.0.1:61100", "127.0.0.1:8080");
    let mut frames = c.handshake();
    let mut cl = h2b::PREFACE.to_vec();
    cl.extend(h2b::headers(
        1,
        &[(":method", "GET"), (":path", "/one"), (":authority", "x")],
        true,
    ));
    cl.extend(h2b::headers(
        3,
        &[(":method", "GET"), (":path", "/two"), (":authority", "x")],
        true,
    ));
    frames.push(c.send(true, &cl));
    let mut sv = h2b::headers(3, &[(":status", "200")], false);
    sv.extend(h2b::headers(1, &[(":status", "404")], true));
    sv.extend(h2b::data(3, b"second body", true));
    frames.push(c.send(false, &sv));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    type Row = (Option<u32>, String, Option<u16>, Option<String>);
    let mut got: Vec<Row> = fl
        .iter()
        .map(|f| {
            (
                f.stream_id,
                f.http.as_ref().unwrap().path.clone().unwrap(),
                f.response.as_ref().and_then(|r| r.status),
                f.response.as_ref().and_then(|r| r.body_preview.clone()),
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            (Some(1), "/one".into(), Some(404), None),
            (
                Some(3),
                "/two".into(),
                Some(200),
                Some("second body".into())
            ),
        ]
    );
    assert!(
        fl.iter()
            .all(|f| f.kind == FlowKind::Http2 && f.direction == Direction::Inbound)
    );

    // Upgrade: h2c — the HTTP/1.1 request's response arrives on stream 1.
    let mut p = Pipeline::new(None);
    let mut c = Conv::new("127.0.0.1:61101", "127.0.0.1:8080");
    let mut frames = c.handshake();
    frames.push(c.send(
        true,
        b"GET /up HTTP/1.1\r\nHost: x\r\nConnection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AAMAAABkAAQAAP__\r\n\r\n",
    ));
    let mut sv =
        b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: h2c\r\n\r\n".to_vec();
    sv.extend(h2b::settings());
    sv.extend(h2b::headers(1, &[(":status", "200")], false));
    frames.push(c.send(false, &sv));
    let mut cl = h2b::PREFACE.to_vec();
    cl.extend(h2b::settings());
    cl.extend(h2b::headers(
        3,
        &[(":method", "GET"), (":path", "/next"), (":authority", "x")],
        true,
    ));
    frames.push(c.send(true, &cl));
    let mut sv = h2b::data(1, b"upgraded!", true);
    sv.extend(h2b::headers(3, &[(":status", "204")], true));
    frames.push(c.send(false, &sv));
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    assert_eq!(fl.len(), 2, "{fl:#?}");
    let up = fl.iter().find(|f| f.stream_id == Some(1)).unwrap();
    assert_eq!(up.kind, FlowKind::Http2);
    assert_eq!(up.http.as_ref().unwrap().version, "HTTP/1.1");
    let r = up.response.as_ref().unwrap();
    assert_eq!((r.status, r.version.as_str()), (Some(200), "HTTP/2"));
    assert_eq!(r.body_preview.as_deref(), Some("upgraded!"));
    assert!(up.note.as_deref().unwrap().contains("h2c"));
    let next = fl.iter().find(|f| f.stream_id == Some(3)).unwrap();
    assert_eq!(next.response.as_ref().unwrap().status, Some(204));
}

#[test]
fn h2_joined_mid_stream_degrades_and_resets_are_noted() {
    let mut p = Pipeline::new(None);
    let mut attr = Fake {
        pid: 1,
        sockets: vec![(sa("10.0.0.2:50200"), sa("10.0.0.8:443"))],
        ..Default::default()
    };
    let mut c = Conv::new("10.0.0.2:50200", "10.0.0.8:443");
    // No handshake: capture starts in the middle of the connection.
    let mut blk = Vec::new();
    crate::net::hpack::encode::indexed(&mut blk, 3); // :method POST
    crate::net::hpack::encode::indexed(&mut blk, 70); // unknown dynamic entry
    crate::net::hpack::encode::literal_indexed(&mut blk, ":path", "/late", false);
    let mut cl = h2b::frame(1, 0x4, 41, &blk);
    cl.extend(h2b::rst(41, 8));
    let frames = vec![c.send(true, &cl)];
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    let fl = final_flows(&out);
    assert_eq!(fl.len(), 1, "{fl:#?}");
    let f = &fl[0];
    assert_eq!(f.kind, FlowKind::Http2);
    let req = f.http.as_ref().unwrap();
    assert_eq!(req.path.as_deref(), Some("/late"));
    assert_eq!(req.undecoded_headers, 1);
    assert!(
        f.note.as_deref().unwrap().contains("not decodable"),
        "{:?}",
        f.note
    );
    assert!(f.end_ms.is_some());
}

#[test]
fn http1_credentials_are_redacted_unless_revealed() {
    for reveal in [false, true] {
        let mut p = Pipeline::with(
            None,
            Arc::new(AtomicU64::new(1)),
            PipelineOptions {
                reveal,
                skip_remote: None,
            },
        );
        let mut attr = Fake {
            pid: 1,
            sockets: vec![(sa("10.0.0.2:50300"), sa("10.0.0.9:80"))],
            ..Default::default()
        };
        let mut c = Conv::new("10.0.0.2:50300", "10.0.0.9:80");
        let mut frames = c.handshake();
        frames.push(c.send(
            true,
            b"GET /x?access_token=abc HTTP/1.1\r\nHost: api\r\nAuthorization: Basic dXNlcjpwYXNz\r\nCookie: sid=123\r\n\r\n",
        ));
        frames.push(c.send(
            false,
            b"HTTP/1.1 200 OK\r\nSet-Cookie: sid=456; Path=/\r\nContent-Length: 22\r\n\r\n{\"password\":\"hunter2\"}",
        ));
        let out = run(&mut p, &mut attr, &frames, LinkType::Null);
        let f = &final_flows(&out)[0];
        let req = f.http.as_ref().unwrap();
        let resp = f.response.as_ref().unwrap();
        if reveal {
            assert_eq!(req.header("authorization"), Some("Basic dXNlcjpwYXNz"));
            assert_eq!(req.path.as_deref(), Some("/x?access_token=abc"));
            assert!(resp.body_preview.as_deref().unwrap().contains("hunter2"));
            assert!(!req.redacted && !resp.redacted);
        } else {
            assert_eq!(
                req.header("authorization"),
                Some("Basic [redacted, 12 chars]")
            );
            assert_eq!(req.header("cookie"), Some("sid=[redacted, 3 chars]"));
            assert_eq!(
                req.path.as_deref(),
                Some("/x?access_token=[redacted, 3 chars]")
            );
            assert_eq!(
                resp.header("set-cookie"),
                Some("sid=[redacted, 3 chars]; Path=/")
            );
            assert!(!resp.body_preview.as_deref().unwrap().contains("hunter2"));
            assert!(req.redacted && resp.redacted);
        }
    }
}

#[test]
fn connections_to_the_proxy_are_counted_not_decoded() {
    let proxy = sa("127.0.0.1:18080");
    let mut p = Pipeline::with(
        None,
        Arc::new(AtomicU64::new(1)),
        PipelineOptions {
            reveal: false,
            skip_remote: Some(proxy),
        },
    );
    let mut attr = Fake {
        pid: 1,
        sockets: vec![(sa("127.0.0.1:50400"), proxy)],
        ..Default::default()
    };
    let mut c = Conv::new("127.0.0.1:50400", "127.0.0.1:18080");
    let mut frames = c.handshake();
    frames.push(c.send(
        true,
        b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
    ));
    frames.extend(c.close());
    let out = run(&mut p, &mut attr, &frames, LinkType::Null);
    assert!(flows(&out).is_empty(), "{out:#?}");
    assert!(
        out.iter()
            .any(|o| matches!(o, Output::ConnUpdate { bytes_out, .. } if *bytes_out > 0))
    );
}
