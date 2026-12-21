//! The newline-delimited JSON stream (what `earwig stream` prints and Pluck
//! reads) round-trips and carries the schema version.

use std::collections::BTreeMap;

use earwig_core::*;

fn frame(f: &str) -> Frame {
    Frame {
        function: f.into(),
        module: "server".into(),
        namespace: Some("server::cache".into()),
        source: Some("cache.rs:42".into()),
        missing_symbols: false,
    }
}

fn populated_profile() -> ProfileSample {
    let mut handle = CallNode::leaf("server", "server::http::handle", 900);
    handle.namespace = Some("server::http".into());
    handle.source = Some("http.rs:10".into());
    handle.self_samples = 890;
    handle.children = vec![CallNode::leaf(
        "libsystem_kernel.dylib",
        "__semwait_signal",
        10,
    )];
    handle.children[0].waiting = true;
    let mut thread = CallNode::leaf("", "Thread_1 main", 1000);
    thread.thread = true;
    thread.self_samples = 100;
    thread.children = vec![handle];
    let mut root = CallNode::leaf("", "all threads", 1000);
    root.self_samples = 0;
    root.children = vec![thread];
    let module = |name: &str, kind| ModuleTime {
        name: name.into(),
        kind,
        self_samples: 890,
        total_samples: 900,
        self_us: 890_000,
        total_us: 900_000,
        functions: 1,
        sample_count: 1000,
    };
    ProfileSample {
        pid: 4242,
        ts_ms: 2,
        duration_ms: 1000,
        interval_us: 1000,
        sample_count: 1000,
        functions: vec![FunctionTime {
            module: "server".into(),
            function: "server::http::handle".into(),
            self_samples: 890,
            total_samples: 900,
            self_us: 890_000,
            total_us: 900_000,
            namespace: Some("server::http".into()),
            source: Some("http.rs:10".into()),
            sample_count: 1000,
            waiting: false,
            missing_symbols: false,
            origin: None,
        }],
        call_tree: Some(root),
        id: 11,
        source: ProfileSource::Sample,
        process: Some("server".into()),
        threads: 1,
        waiting_samples: 10,
        missing_symbol_samples: 0,
        modules: vec![module("server::http", ModuleKind::Namespace)],
        images: vec![module("server", ModuleKind::Image)],
        warnings: vec!["example warning".into()],
        partial: true,
        timelines: Vec::new(),
        timelines_shed: false,
        untimed_reason: None,
    }
}

fn populated_heap() -> HeapSnapshot {
    HeapSnapshot {
        pid: 4242,
        ts_ms: 3,
        physical_footprint: Some(10 << 20),
        malloc_bytes: Some(4 << 20),
        malloc_count: Some(1234),
        by_type: vec![HeapTypeStat {
            name: "malloc in server::cache::insert".into(),
            module: Some("server".into()),
            count: 10,
            bytes: 640,
            kind: Some("C".into()),
        }],
        id: 12,
        source: ProfileSource::MallocTools,
        footprint_peak: Some(11 << 20),
        size_classes: vec![SizeClass {
            size: 64,
            count: 10,
        }],
        zones: vec![MallocZone {
            name: "DefaultMallocZone_0x1".into(),
            virtual_bytes: 1 << 20,
            resident_bytes: 1 << 19,
            dirty_bytes: 1 << 19,
            allocations: 1234,
            allocated_bytes: 4 << 20,
            frag_percent: 3,
        }],
        regions: vec![VmRegion {
            name: "Malloc Small".into(),
            virtual_bytes: 8 << 20,
            resident_bytes: 4 << 20,
            dirty_bytes: 4 << 20,
            regions: 2,
        }],
        js_heap: Some(JsHeap {
            used_bytes: 1 << 20,
            total_bytes: 2 << 20,
        }),
        python: None,
        notes: vec!["Derived 3 type names".into()],
    }
}

fn populated_leaks() -> LeakReport {
    LeakReport {
        id: 13,
        pid: 4242,
        ts_ms: 4,
        leak_count: 2,
        leaked_bytes: 512,
        malloc_count: Some(100),
        malloc_bytes: Some(1 << 20),
        groups: vec![LeakGroup {
            name: "malloc".into(),
            size: 256,
            count: 2,
            bytes: 512,
            stack: vec![frame("main"), frame("server::cache::leak")],
        }],
        has_stacks: true,
        notes: vec!["Process 4242 is not debuggable".into()],
    }
}

fn populated_alloc_sites() -> AllocSites {
    AllocSites {
        id: 14,
        pid: 4242,
        ts_ms: 5,
        source: ProfileSource::MallocTools,
        total_count: 111,
        total_bytes: 9 << 20,
        sites: vec![AllocSite {
            function: "server::cache::insert".into(),
            module: "server".into(),
            namespace: Some("server::cache".into()),
            source: Some("cache.rs:42".into()),
            count: 111,
            bytes: 9 << 20,
            stack: vec![frame("main"), frame("server::cache::insert")],
        }],
        notes: vec![],
    }
}

fn envelopes() -> Vec<Envelope> {
    let caps = capabilities();
    let process = ProcessInfo {
        pid: 4242,
        name: "server".into(),
        command: "./server --port 8000".into(),
        path: Some("/Users/me/server".into()),
    };
    let conn = Connection {
        id: 7,
        pid: 4242,
        process: "server".into(),
        protocol: Protocol::Tcp,
        local: "10.0.0.2:50001".parse().unwrap(),
        remote: "[2600:1f18::1]:443".parse().unwrap(),
        host: Some("s3.us-east-1.amazonaws.com".into()),
        host_source: Some(HostSource::Sni),
        service: services::classify(Some("s3.us-east-1.amazonaws.com"), 443, Protocol::Tcp),
        state: ConnState::Established,
        direction: Direction::Outbound,
        bytes_in: Some(31_034),
        bytes_out: None,
        first_seen_ms: 1_714_557_600_000,
        last_seen_ms: 1_714_557_601_000,
        closed_ms: None,
    };
    let mut fields = BTreeMap::new();
    fields.insert("status".to_string(), "200".to_string());
    let log = LogRecord {
        id: 8,
        pid: 4242,
        ts_ms: 1_714_557_600_123,
        level: Level::Warn,
        source: LogSource::File {
            path: "/var/log/server.log".into(),
        },
        target: Some("http".into()),
        message: "slow \"request\"\nsecond line".into(),
        fields,
        format: LineFormat::Logfmt,
        raw: "level=warn msg=...".into(),
        access: None,
    };
    let request = HttpMessage {
        is_request: true,
        method: Some("POST".into()),
        path: Some("/items?x=1".into()),
        status: None,
        version: "HTTP/1.1".into(),
        headers: vec![
            ("Host".into(), "localhost:8000".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body_len: Some(13),
        ts_ms: 1_714_557_600_100,
        head_bytes: 80,
        chunked: false,
        body_preview: Some("{\"name\":\"x\"}".into()),
        body_truncated: false,
        complete: true,
        trailers: vec![],
        undecoded_headers: 0,
        redacted: false,
    };
    let response = HttpMessage {
        is_request: false,
        method: None,
        path: None,
        status: Some(201),
        version: "HTTP/1.1".into(),
        headers: vec![("Transfer-Encoding".into(), "chunked".into())],
        body_len: Some(5000),
        ts_ms: 1_714_557_600_112,
        head_bytes: 60,
        chunked: true,
        body_preview: Some("ok\u{b7}\n".into()),
        body_truncated: true,
        complete: true,
        trailers: vec![("x-checksum".into(), "abc".into())],
        undecoded_headers: 1,
        redacted: true,
    };
    let http_flow = Flow {
        id: 1,
        connection_id: Some(7),
        ts_ms: 1_714_557_600_100,
        protocol: Protocol::Tcp,
        local: "127.0.0.1:8000".parse().unwrap(),
        remote: "127.0.0.1:61000".parse().unwrap(),
        direction: Direction::Inbound,
        bytes: 5153,
        packets: 6,
        sni: None,
        http: Some(request),
        preview: None,
        kind: FlowKind::Http,
        pid: Some(4242),
        process: None,
        host: Some("localhost".into()),
        service: None,
        bytes_in: 93,
        bytes_out: 5060,
        end_ms: Some(1_714_557_600_120),
        response: Some(response),
        alpn: vec![],
        note: None,
        stream_id: None,
        grpc: None,
        proxied: false,
        decrypted: false,
        tapped: false,
        aws: None,
        thread: Some(77_001),
        peer_thread: None,
        body_summary: None,
        detail_dropped: false,
        in_process: false,
        peer_pid: None,
        peer_process: None,
    };
    let tls_flow = Flow {
        id: 2,
        connection_id: Some(7),
        ts_ms: 1_714_557_600_200,
        protocol: Protocol::Tcp,
        local: "10.0.0.2:50001".parse().unwrap(),
        remote: "[2600:1f18::1]:443".parse().unwrap(),
        direction: Direction::Outbound,
        bytes: 31_034,
        packets: 40,
        sni: Some("s3.us-east-1.amazonaws.com".into()),
        http: None,
        preview: None,
        kind: FlowKind::Tls,
        pid: Some(4242),
        process: None,
        host: Some("s3.us-east-1.amazonaws.com".into()),
        service: services::classify(Some("s3.us-east-1.amazonaws.com"), 443, Protocol::Tcp),
        bytes_in: 30_000,
        bytes_out: 1_034,
        end_ms: None,
        response: None,
        alpn: vec!["h2".into(), "http/1.1".into()],
        note: Some("example note".into()),
        stream_id: None,
        grpc: None,
        proxied: true,
        decrypted: false,
        tapped: false,
        aws: None,
        thread: Some(77_001),
        peer_thread: None,
        body_summary: None,
        detail_dropped: false,
        in_process: false,
        peer_pid: None,
        peer_process: None,
    };
    let grpc_flow = Flow {
        id: 3,
        connection_id: Some(9),
        kind: FlowKind::Grpc,
        stream_id: Some(5),
        proxied: true,
        decrypted: true,
        host: Some("api.example.com".into()),
        grpc: Some(GrpcCall {
            service: "demo.v1.Echo".into(),
            method: "Say".into(),
            status: Some(5),
            message: Some("not found: \u{e9}".into()),
            encoding: Some("gzip".into()),
            request_count: 1,
            response_count: 2,
            request_bytes: 12,
            response_bytes: 40,
            requests: vec![GrpcMessage {
                index: 0,
                ts_ms: 1_714_557_600_300,
                length: 7,
                compressed: true,
                fields: vec![ProtoField {
                    number: 1,
                    wire: WireType::Len,
                    value: "\"hi\"".into(),
                    fields: vec![ProtoField {
                        number: 2,
                        wire: WireType::Varint,
                        value: "150".into(),
                        fields: vec![],
                    }],
                }],
                note: Some("gzip, 20 bytes inflated".into()),
                hex: Some("0a 02 68 69".into()),
            }],
            responses: vec![GrpcMessage::default()],
        }),
        http: Some(HttpMessage {
            is_request: true,
            method: Some("POST".into()),
            path: Some("/demo.v1.Echo/Say".into()),
            version: "HTTP/2".into(),
            headers: vec![("authorization".into(), "Bearer [redacted, 20 chars]".into())],
            redacted: true,
            ..HttpMessage::default()
        }),
        response: Some(HttpMessage {
            status: Some(200),
            version: "HTTP/2".into(),
            trailers: vec![("grpc-status".into(), "5".into())],
            ..HttpMessage::default()
        }),
        ..Flow::default()
    };
    let mut proxy = ProxyStatus::default();
    proxy.running = true;
    proxy.address = Some("127.0.0.1:18080".into());
    proxy.ca_cert = Some("/tmp/ca/earwig-ca.pem".into());
    proxy.ca_name = Some("earwig local CA (box)".into());
    proxy.passthrough = vec!["pinned.example.com".into()];
    proxy.connections = 4;
    proxy.decrypted = 3;
    proxy.rejected_hosts = vec!["app.example.com".into()];
    let profile = populated_profile();
    let heap = populated_heap();
    let events = vec![
        Event::Started(SessionInfo {
            session: "4242-1".into(),
            process,
            launched: false,
            capabilities: caps,
            earwig_version: "0.1.0".into(),
        }),
        Event::Connection(conn),
        Event::Log(log),
        Event::Flow(Box::new(http_flow)),
        Event::Flow(Box::new(tls_flow)),
        Event::Flow(Box::new(grpc_flow)),
        Event::Proxy(proxy),
        Event::ProfileSample(Box::new(profile)),
        Event::HeapSnapshot(Box::new(heap)),
        Event::Leaks(Box::new(populated_leaks())),
        Event::AllocSites(Box::new(populated_alloc_sites())),
        Event::Notice(Notice {
            level: NoticeLevel::Info,
            message: "tailing /var/log/server.log".into(),
        }),
        Event::Exited(ExitInfo {
            code: Some(0),
            signal: None,
        }),
    ];
    events
        .into_iter()
        .enumerate()
        .map(|(i, event)| Envelope {
            schema: SCHEMA_VERSION,
            session: "4242-1".into(),
            seq: i as u64,
            pid: 4242,
            ts_ms: 1_714_557_600_000 + i as u64,
            event,
        })
        .collect()
}

#[test]
fn every_event_type_round_trips_as_one_json_line() {
    let input = envelopes();
    let stream: String = input.iter().map(|e| e.to_json_line() + "\n").collect();
    assert_eq!(stream.lines().count(), input.len(), "one event per line");
    let output: Vec<Envelope> = stream
        .lines()
        .map(|l| Envelope::from_json_line(l).unwrap())
        .collect();
    assert_eq!(output, input);
}

#[test]
fn lines_carry_schema_version_and_type_tag() {
    for env in envelopes() {
        let v: serde_json::Value = serde_json::from_str(&env.to_json_line()).unwrap();
        assert_eq!(v["schema"], SCHEMA_VERSION);
        assert_eq!(v["event"]["type"], env.event.kind());
        assert!(v["event"].get("data").is_some() || env.event.kind() == "unknown");
    }
    assert_eq!(SCHEMA_VERSION, 1);
}

#[test]
fn unknown_event_types_are_tolerated() {
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"from_the_future","data":{"x":1}}}"#;
    let env = Envelope::from_json_line(line).unwrap();
    assert_eq!(env.event, Event::Unknown);
}

#[test]
fn added_optional_fields_may_be_absent() {
    // A minimal connection as an older producer might write it.
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"connection","data":{"id":1,"pid":1,"process":"p","protocol":"tcp","local":"127.0.0.1:1","remote":"127.0.0.1:2","state":"established","direction":"outbound","first_seen_ms":0,"last_seen_ms":0}}}"#;
    let env = Envelope::from_json_line(line).unwrap();
    let Event::Connection(c) = env.event else {
        panic!("not a connection")
    };
    assert_eq!((c.host, c.bytes_in, c.closed_ms), (None, None, None));
    assert_eq!(c.host_source, None);
}

#[test]
fn flows_from_an_older_producer_still_parse() {
    // A flow as phase 1 defined it: no kind, response, byte split, ...
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"flow","data":{"id":1,"ts_ms":0,"protocol":"tcp","local":"127.0.0.1:1","remote":"127.0.0.1:2","direction":"inbound","bytes":10,"packets":1,"http":{"is_request":true,"method":"GET","path":"/","version":"HTTP/1.1"}}}}"#;
    let env = Envelope::from_json_line(line).unwrap();
    let Event::Flow(f) = env.event else {
        panic!("not a flow")
    };
    assert_eq!(f.kind, FlowKind::Tcp);
    assert_eq!((f.bytes_in, f.end_ms, f.response), (0, None, None));
    assert_eq!(
        (f.stream_id, f.grpc, f.proxied, f.decrypted),
        (None, None, false, false)
    );
    let h = f.http.unwrap();
    assert!(!h.complete && !h.redacted && h.trailers.is_empty());
}

#[test]
fn new_kinds_and_events_degrade_for_older_and_newer_consumers() {
    // A flow kind from a newer producer.
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"flow","data":{"id":1,"ts_ms":0,"protocol":"tcp","local":"127.0.0.1:1","remote":"127.0.0.1:2","direction":"outbound","bytes":0,"packets":0,"kind":"http3"}}}"#;
    let Event::Flow(f) = Envelope::from_json_line(line).unwrap().event else {
        panic!("not a flow")
    };
    assert_eq!(f.kind, FlowKind::Unknown);
    // A sparse proxy status.
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"proxy","data":{"running":true}}}"#;
    let Event::Proxy(p) = Envelope::from_json_line(line).unwrap().event else {
        panic!("not a proxy status")
    };
    assert!(p.running && p.address.is_none() && p.rejected_hosts.is_empty());
    assert_eq!(Event::Proxy(p).kind(), "proxy");
    // gRPC and HTTP/2 kinds spell as documented.
    assert_eq!(serde_json::to_string(&FlowKind::Grpc).unwrap(), "\"grpc\"");
    assert_eq!(
        serde_json::to_string(&FlowKind::Http2).unwrap(),
        "\"http2\""
    );
}

#[test]
fn profile_events_from_an_older_producer_still_parse() {
    // ProfileSample and HeapSnapshot as phase 1 defined them.
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"profile_sample","data":{"pid":1,"ts_ms":0,"duration_ms":1000,"interval_us":1000,"sample_count":10,"functions":[{"module":"m","function":"f","self_samples":1,"total_samples":2,"self_us":1000,"total_us":2000}],"call_tree":{"module":"m","function":"f","samples":10}}}}"#;
    let Event::ProfileSample(p) = Envelope::from_json_line(line).unwrap().event else {
        panic!("not a profile")
    };
    assert_eq!((p.id, p.source, p.threads), (0, ProfileSource::Sample, 0));
    assert!(p.functions[0].namespace.is_none() && p.modules.is_empty());
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"heap_snapshot","data":{"pid":1,"ts_ms":0,"malloc_bytes":5}}}"#;
    let Event::HeapSnapshot(h) = Envelope::from_json_line(line).unwrap().event else {
        panic!("not a heap snapshot")
    };
    assert_eq!((h.malloc_bytes, h.js_heap), (Some(5), None));
    // A source from a newer producer.
    let line = r#"{"schema":1,"session":"s","seq":0,"pid":1,"ts_ms":0,"event":{"type":"heap_snapshot","data":{"pid":1,"ts_ms":0,"source":"jvm_agent"}}}"#;
    let Event::HeapSnapshot(h) = Envelope::from_json_line(line).unwrap().event else {
        panic!("not a heap snapshot")
    };
    assert_eq!(h.source, ProfileSource::Unknown);
}

#[test]
fn capabilities_carry_the_fix() {
    let c = capabilities();
    let v = serde_json::to_value(&c).unwrap();
    let pc = v["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["feature"] == "packet_capture")
        .unwrap();
    assert!(pc.get("fix").is_some());
    // Older producers had no `fix`.
    let old = r#"{"feature":"packet_capture","available":false,"detail":"x"}"#;
    let f: FeatureStatus = serde_json::from_str(old).unwrap();
    assert_eq!(f.fix, None);
}
