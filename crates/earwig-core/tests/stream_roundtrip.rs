//! The newline-delimited JSON stream (what `earwig stream` prints and Pluck
//! reads) round-trips and carries the schema version.

use std::collections::BTreeMap;

use earwig_core::*;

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
        host: Some("localhost".into()),
        service: None,
        bytes_in: 93,
        bytes_out: 5060,
        end_ms: Some(1_714_557_600_120),
        response: Some(response),
        alpn: vec![],
        note: None,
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
        host: Some("s3.us-east-1.amazonaws.com".into()),
        service: services::classify(Some("s3.us-east-1.amazonaws.com"), 443, Protocol::Tcp),
        bytes_in: 30_000,
        bytes_out: 1_034,
        end_ms: None,
        response: None,
        alpn: vec!["h2".into(), "http/1.1".into()],
        note: Some("example note".into()),
    };
    let profile = ProfileSample {
        pid: 4242,
        ts_ms: 2,
        duration_ms: 1000,
        interval_us: 1000,
        sample_count: 1000,
        functions: vec![FunctionTime {
            module: "server".into(),
            function: "handle".into(),
            self_samples: 10,
            total_samples: 900,
            self_us: 10_000,
            total_us: 900_000,
        }],
        call_tree: Some(CallNode {
            module: "server".into(),
            function: "main".into(),
            samples: 1000,
            children: vec![],
        }),
    };
    let heap = HeapSnapshot {
        pid: 4242,
        ts_ms: 3,
        physical_footprint: Some(10 << 20),
        malloc_bytes: Some(4 << 20),
        malloc_count: Some(1234),
        by_type: vec![HeapTypeStat {
            name: "String".into(),
            module: None,
            count: 10,
            bytes: 640,
        }],
    };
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
        Event::ProfileSample(profile),
        Event::HeapSnapshot(heap),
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
    assert!(!f.http.unwrap().complete);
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
