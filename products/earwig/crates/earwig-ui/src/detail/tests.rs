//! The panes from rows decoded by earwig's own HTTP parser and redacted
//! the way the session redacts them (`decode.rs`'s `protect`): what each
//! pane says, what it says when a part is missing, that no secret comes
//! back in any pane or copy, and the bound.

use super::*;
use earwig_core::net::grpc::Splitter;
use earwig_core::net::http::{HttpEvent, HttpHalf};
use earwig_core::net::reasm::Chunk;
use earwig_core::{Direction, FlowKind, GrpcCall, HttpMessage, redact};

use build::{
    ACCESS_LOG, DROPPED, ENCRYPTED, HTML_AS_TEXT, JSON_ENDS_EARLY, NO_REQUEST_BODY,
    NO_RESPONSE_YET, POLLED, REDACTED, REQUEST_NOT_CAPTURED, SHOW_MAX, TLS_NOT_TIMED, TUNNELLED,
};

const T0: u64 = 1_765_000_000_000;

/// Decode raw HTTP/1.x bytes as capture does, then redact as the session
/// does by default.
fn decode(raw: &[u8], is_request: bool, ts: u64, method: Option<&str>) -> HttpMessage {
    let mut half = if is_request {
        HttpHalf::requests()
    } else {
        HttpHalf::responses()
    };
    if let Some(m) = method {
        half.expect_response_to(m);
    }
    let mut events = half.feed(&Chunk::Data(raw.to_vec()), ts);
    events.extend(half.close(ts));
    let mut msg: Option<HttpMessage> = None;
    for e in events {
        match e {
            HttpEvent::Head(m) => msg = Some(m),
            HttpEvent::End {
                body_len,
                preview,
                truncated,
                ..
            } => {
                let m = msg.as_mut().unwrap();
                m.body_len = Some(body_len);
                m.body_preview = preview;
                m.body_truncated = truncated;
                m.complete = true;
            }
            _ => {}
        }
    }
    let mut m = msg.unwrap();
    // As `decode.rs` does unless the session reveals secrets.
    let mut any = redact::redact_headers(&mut m.headers);
    if let Some(p) = m.path.as_ref().and_then(|p| redact::redact_target(p)) {
        m.path = Some(p);
        any = true;
    }
    if let Some(b) = m.body_preview.as_ref().and_then(|b| redact::redact_body(b)) {
        m.body_preview = Some(b);
        any = true;
    }
    m.redacted |= any;
    m
}

fn exchange(req: &[u8], resp: Option<&[u8]>, wait_ms: u64, download_ms: u64) -> Flow {
    let q = decode(req, true, T0, None);
    let method = q.method.clone();
    let r = resp.map(|r| decode(r, false, T0 + wait_ms, method.as_deref()));
    Flow {
        id: 7,
        connection_id: Some(3),
        ts_ms: T0,
        kind: FlowKind::Http,
        local: "127.0.0.1:52100".parse().unwrap(),
        remote: "127.0.0.1:8080".parse().unwrap(),
        direction: Direction::Outbound,
        pid: Some(4242),
        process: Some("orders-api".into()),
        host: Some("localhost".into()),
        end_ms: r.as_ref().map(|_| T0 + wait_ms + download_ms),
        http: Some(q),
        response: r,
        ..Flow::default()
    }
}

const SECRETS: &[&str] = &[
    "SECRET-QUERY",
    "SECRET-BEARER",
    "SECRET-JSON",
    "hunter2",
    "SECRET-COOKIE",
];

fn all_text(b: &Built) -> String {
    DetailTab::ALL.iter().map(|t| b.tab_text(*t)).collect()
}

/// Every pane, the parsed and the as-sent views, and every copy: no
/// secret.
fn assert_no_secret(f: &Flow) {
    let b = Built::new(f);
    let mut texts = vec![all_text(&b), b.query_source.clone()];
    for p in [&b.request_body, &b.preview, &b.response] {
        match &p.body {
            Body::Json { source, .. } | Body::Form { source, .. } => texts.push(source.clone()),
            _ => {}
        }
    }
    texts.extend(crate::copy::flow_curl(f));
    texts.extend(crate::copy::flow_url(f));
    texts.extend(b.response_text().ok());
    for t in &texts {
        for s in SECRETS {
            assert!(!t.contains(s), "{s} shown:\n{t}");
        }
    }
}

const JSON_BODY: &str =
    r#"{"orders":[{"id":1042,"total":"129.00"}],"token":"SECRET-JSON","next":null}"#;

fn json_call() -> Flow {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{JSON_BODY}",
        JSON_BODY.len()
    );
    exchange(
        b"GET /api/orders?status=open&access_token=SECRET-QUERY&q=green%20tea HTTP/1.1\r\n\
          Host: localhost:8080\r\nAuthorization: Bearer SECRET-BEARER\r\n\
          Cookie: sid=SECRET-COOKIE\r\nAccept: application/json\r\n\r\n",
        Some(resp.as_bytes()),
        182,
        3,
    )
}

#[test]
fn a_json_api_call_reads_as_developer_tools_show_it() {
    let f = json_call();
    let b = Built::new(&f);
    let headers = b.tab_text(DetailTab::Headers);
    for want in [
        "General\n",
        "  Request URL: http://localhost:8080/api/orders?status=open&access_token=[redacted, 12 chars]&q=green%20tea\n",
        "  Request Method: GET\n",
        "  Status Code: 200 OK\n",
        "  Remote Address: 127.0.0.1:8080\n",
        "  Process: orders-api (pid 4242)\n",
        "  Protocol: HTTP/1.1\n",
        "  Seen by: packet capture\n",
        "\nResponse Headers (2)\n  Content-Type: application/json\n",
        "\nRequest Headers (4)\n  Host: localhost:8080\n  Authorization: Bearer [redacted, 13 chars]\n",
        REDACTED,
    ] {
        assert!(headers.contains(want), "{want:?} not in:\n{headers}");
    }
    // Developer tools' order: General, the response's headers, the
    // request's.
    let at = |s: &str| headers.find(s).unwrap();
    assert!(
        at("General") < at("Response Headers") && at("Response Headers") < at("Request Headers")
    );

    let payload = b.tab_text(DetailTab::Payload);
    assert!(
        payload.contains(
            "Query String Parameters (3)\n  status: open\n  access_token: [redacted, 12 chars]\n  q: green tea\n"
        ),
        "{payload}"
    );
    assert!(
        payload.contains(&format!("Request Payload\n  {NO_REQUEST_BODY}\n")),
        "{payload}"
    );

    let preview = b.tab_text(DetailTab::Preview);
    assert!(
        preview.contains(
            "{3}\n  orders: [1]\n    0: {2}\n      id: 1042\n      total: \"129.00\"\n  token: \"[redacted, 11 chars]\"\n  next: null\n"
        ),
        "{preview}"
    );
    let response = b.tab_text(DetailTab::Response);
    assert!(response.contains("75 B, all of it kept\n"), "{response}");
    assert!(response.contains("{\"orders\":[{\"id\":1042"), "{response}");

    let timing = b.tab_text(DetailTab::Timing);
    for want in [
        "Waiting for the response: 182ms  (request head seen to response head seen)\n",
        "Content download: 3ms  (response head to its last byte)\n",
        "Total: 185ms  (first byte seen to last)\n",
    ] {
        assert!(timing.contains(want), "{want:?} not in:\n{timing}");
    }
    // Plain HTTP: no handshake row to explain.
    assert!(!timing.contains("TLS handshake"), "{timing}");
    assert_no_secret(&f);
}

#[test]
fn a_form_post_shows_its_fields_parsed_and_as_sent() {
    let f = exchange(
        b"POST /login?next=%2Fhome HTTP/1.1\r\nHost: localhost:8080\r\n\
          Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 39\r\n\r\n\
          user=ada+lovelace&password=hunter2&x=1",
        Some(b"HTTP/1.1 303 See Other\r\nLocation: /home\r\nContent-Length: 0\r\n\r\n"),
        40,
        0,
    );
    let b = Built::new(&f);
    let payload = b.tab_text(DetailTab::Payload);
    assert!(
        payload.contains("Query String Parameters (1)\n  next: /home\n"),
        "{payload}"
    );
    assert!(
        payload.contains("Form Data\n"),
        "a form is Form Data, as developer tools call it:\n{payload}"
    );
    assert!(
        payload.contains("  user: ada lovelace\n  password: [redacted, 7 chars]\n  x: 1\n"),
        "{payload}"
    );
    match &b.request_body.body {
        Body::Form { source, .. } => {
            assert_eq!(source, "user=ada+lovelace&password=[redacted, 7 chars]&x=1")
        }
        other => panic!("{other:?}"),
    }
    assert!(
        b.tab_text(DetailTab::Headers)
            .contains("Status Code: 303 See Other")
    );
    assert!(b.tab_text(DetailTab::Preview).contains("No response body."));
    assert_no_secret(&f);
}

#[test]
fn an_image_is_named_with_its_size_not_drawn() {
    let mut png =
        b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 24\r\n\r\n".to_vec();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x10\0\0\0\x10");
    let f = exchange(
        b"GET /logo.png HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Some(&png),
        5,
        1,
    );
    let b = Built::new(&f);
    let preview = b.tab_text(DetailTab::Preview);
    assert!(
        preview.contains(
            "An image (image/png, 24 B). earwig keeps the start of a body as text, not its bytes, so it cannot draw it here."
        ),
        "{preview}"
    );
    // Response still has what was kept.
    assert!(b.tab_text(DetailTab::Response).contains("PNG"));
}

#[test]
fn a_chunked_response_cut_at_the_capture_size_says_so_everywhere() {
    let item = "{\"id\":12345,\"name\":\"green tea, loose leaf\",\"price\":\"7.50\"},";
    let mut json = String::from("{\"items\":[");
    while json.len() < 40_000 {
        json.push_str(item);
    }
    json.push_str("{\"id\":0}]}");
    let mut raw =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"
            .to_vec();
    for chunk in json.as_bytes().chunks(4096) {
        raw.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        raw.extend_from_slice(chunk);
        raw.extend_from_slice(b"\r\n");
    }
    raw.extend_from_slice(b"0\r\n\r\n");
    let f = exchange(
        b"GET /api/items HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Some(&raw),
        20,
        90,
    );
    let resp = f.response.as_ref().unwrap();
    assert!(resp.body_truncated && resp.chunked);
    let b = Built::new(&f);
    let response = b.tab_text(DetailTab::Response);
    let total = earwig_core::table::human_bytes(json.len() as u64);
    assert!(
        response.contains(&format!("{total}, chunked\n")),
        "{response}"
    );
    assert!(
        response.contains(&format!(
            "The body is {total}; earwig kept its first 16.0 KB (bodies are kept up to 16 KB)."
        )),
        "{response}"
    );
    let preview = b.tab_text(DetailTab::Preview);
    assert!(preview.contains(JSON_ENDS_EARLY), "{preview}");
    assert!(preview.contains("  items: ["), "{preview}");
    match &b.preview.body {
        Body::Json { tree, .. } => assert!(tree.ended_early && !tree.capped),
        other => panic!("{other:?}"),
    }
}

#[test]
fn html_is_text_and_never_run() {
    let f = exchange(
        b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n",
        Some(b"HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\nContent-Length: 50\r\n\r\n<html><body><h1>502 Bad Gateway</h1></body></html>"),
        5,
        1,
    );
    let b = Built::new(&f);
    let preview = b.tab_text(DetailTab::Preview);
    assert!(
        preview.contains(HTML_AS_TEXT) && preview.contains("<h1>502"),
        "{preview}"
    );
}

fn grpc_flow() -> Flow {
    // `orders.v1.Orders/Get {id: 1042}` and its answer, framed as gRPC
    // and split by earwig's own splitter.
    let mut req = Splitter::new(None);
    req.feed(&[0, 0, 0, 0, 3, 0x08, 0x92, 0x08], T0 + 1);
    let mut resp = Splitter::new(None);
    let body = [0x08, 0x92, 0x08, 0x12, 0x04, b'o', b'p', b'e', b'n'];
    let mut framed = vec![0, 0, 0, 0, body.len() as u8];
    framed.extend_from_slice(&body);
    resp.feed(&framed, T0 + 9);
    Flow {
        id: 9,
        ts_ms: T0,
        kind: FlowKind::Grpc,
        stream_id: Some(1),
        remote: "127.0.0.1:50051".parse().unwrap(),
        end_ms: Some(T0 + 10),
        http: Some(HttpMessage {
            is_request: true,
            method: Some("POST".into()),
            path: Some("/orders.v1.Orders/Get".into()),
            version: "HTTP/2".into(),
            headers: vec![("content-type".into(), "application/grpc".into())],
            ts_ms: T0,
            complete: true,
            ..HttpMessage::default()
        }),
        response: Some(HttpMessage {
            status: Some(200),
            version: "HTTP/2".into(),
            ts_ms: T0 + 8,
            trailers: vec![("grpc-status".into(), "0".into())],
            complete: true,
            ..HttpMessage::default()
        }),
        grpc: Some(GrpcCall {
            service: "orders.v1.Orders".into(),
            method: "Get".into(),
            status: Some(0),
            request_count: req.count,
            response_count: resp.count,
            request_bytes: req.bytes,
            response_bytes: resp.bytes,
            requests: req.messages,
            responses: resp.messages,
            ..GrpcCall::default()
        }),
        ..Flow::default()
    }
}

#[test]
fn a_grpc_call_shows_its_messages_in_payload_and_response() {
    let b = Built::new(&grpc_flow());
    let headers = b.tab_text(DetailTab::Headers);
    assert!(headers.contains("  gRPC Status: 0 OK\n"), "{headers}");
    assert!(
        headers.contains("Response Trailers (1)\n  grpc-status: 0\n"),
        "{headers}"
    );
    assert!(
        headers.contains("  Protocol: HTTP/2 stream 1\n"),
        "{headers}"
    );
    let payload = b.tab_text(DetailTab::Payload);
    assert!(payload.contains("Request messages\n"), "{payload}");
    assert!(payload.contains("→ request #0"), "{payload}");
    assert!(payload.contains("1042"), "{payload}");
    let response = b.tab_text(DetailTab::Response);
    assert!(response.contains("← response #0"), "{response}");
    assert!(response.contains("\"open\""), "{response}");
    assert!(b.tab_text(DetailTab::Preview).contains("gRPC status 0 OK"));
}

#[test]
fn a_tls_row_says_it_is_encrypted_and_how_to_read_it() {
    let f = Flow {
        id: 11,
        ts_ms: T0,
        kind: FlowKind::Tls,
        remote: "93.184.216.34:443".parse().unwrap(),
        sni: Some("api.example.com".into()),
        alpn: vec!["h2".into(), "http/1.1".into()],
        host: Some("api.example.com".into()),
        bytes_in: 5000,
        bytes_out: 900,
        end_ms: Some(T0 + 2500),
        ..Flow::default()
    };
    let b = Built::new(&f);
    for tab in DetailTab::ALL {
        assert!(b.tab_text(tab).starts_with(ENCRYPTED), "{tab:?}");
    }
    let headers = b.tab_text(DetailTab::Headers);
    assert!(
        headers.contains("  TLS: server name api.example.com, offered h2, http/1.1\n"),
        "{headers}"
    );
    assert!(
        headers.contains("  Remote Address: 93.184.216.34:443\n"),
        "{headers}"
    );
    assert!(!headers.contains("Response Headers"), "{headers}");
    let timing = b.tab_text(DetailTab::Timing);
    assert!(timing.contains("  Open for: 2.5s\n"), "{timing}");
    assert!(
        timing.contains("  TLS handshake: not measured\n"),
        "{timing}"
    );
    assert!(timing.contains(TLS_NOT_TIMED), "{timing}");
    // Through earwig's proxy without decryption: a different reason.
    let tunnelled = Built::new(&Flow { proxied: true, ..f });
    assert!(tunnelled.tab_text(DetailTab::Payload).contains(TUNNELLED));
}

#[test]
fn every_missing_part_says_why() {
    // Bodies dropped by the memory budget.
    let mut f = json_call();
    for m in [f.http.as_mut().unwrap(), f.response.as_mut().unwrap()] {
        m.body_preview = None;
    }
    f.http.as_mut().unwrap().body_len = Some(120);
    f.detail_dropped = true;
    let b = Built::new(&f);
    for tab in [DetailTab::Payload, DetailTab::Preview, DetailTab::Response] {
        assert!(
            b.tab_text(tab).contains(DROPPED),
            "{tab:?}:\n{}",
            b.tab_text(tab)
        );
    }
    assert_eq!(b.response_text(), Err(DROPPED.to_string()));

    // No response yet, and none ever.
    let mut f = json_call();
    f.response = None;
    f.end_ms = None;
    let b = Built::new(&f);
    assert!(
        b.tab_text(DetailTab::Headers)
            .contains(&format!("Response Headers\n  {NO_RESPONSE_YET}"))
    );
    assert!(b.tab_text(DetailTab::Preview).contains(NO_RESPONSE_YET));
    assert!(
        b.tab_text(DetailTab::Timing)
            .contains("Waiting for the response: still waiting")
    );
    f.end_ms = Some(T0 + 30_000);
    f.note = Some("connection reset".into());
    let b = Built::new(&f);
    assert!(
        b.tab_text(DetailTab::Headers)
            .contains("No response (connection reset).")
    );
    assert!(
        b.tab_text(DetailTab::Timing)
            .contains("Waiting for the response: no response came")
    );

    // The request not captured.
    let mut f = json_call();
    f.http = None;
    let b = Built::new(&f);
    assert!(
        b.tab_text(DetailTab::Headers)
            .contains(REQUEST_NOT_CAPTURED)
    );
    assert!(
        b.tab_text(DetailTab::Payload)
            .contains(REQUEST_NOT_CAPTURED)
    );
    assert!(
        b.tab_text(DetailTab::Timing)
            .contains("the request was not captured")
    );

    // A body earwig kept none of.
    let mut f = json_call();
    f.response.as_mut().unwrap().body_preview = None;
    assert!(
        Built::new(&f)
            .tab_text(DetailTab::Response)
            .contains("The body was 75 B, but earwig kept none of it.")
    );

    // Rows that are not HTTP exchanges.
    let log = Flow {
        kind: FlowKind::AccessLog,
        http: Some(HttpMessage {
            is_request: true,
            method: Some("GET".into()),
            path: Some("/healthz".into()),
            ..HttpMessage::default()
        }),
        ..Flow::default()
    };
    let b = Built::new(&log);
    assert!(b.tab_text(DetailTab::Headers).starts_with(ACCESS_LOG));
    assert!(
        b.tab_text(DetailTab::Timing)
            .contains("The access log gives these times")
    );
    let polled = Flow {
        kind: FlowKind::Socket,
        ..Flow::default()
    };
    assert!(
        Built::new(&polled)
            .tab_text(DetailTab::Preview)
            .contains(POLLED)
    );
    let tcp = Flow {
        kind: FlowKind::Tcp,
        preview: Some("SSH-2.0-OpenSSH_9.6".into()),
        note: Some("not HTTP".into()),
        ..Flow::default()
    };
    let b = Built::new(&tcp);
    assert!(
        b.notes[0].starts_with("Not decoded as HTTP (not HTTP)."),
        "{:?}",
        b.notes
    );
    assert!(
        b.tab_text(DetailTab::Response)
            .contains("SSH-2.0-OpenSSH_9.6")
    );
}

#[test]
fn what_a_row_builds_is_bounded_and_let_go_when_it_closes() {
    // A body far past anything capture keeps (another path, a future
    // capture size): cut to SHOW_MAX, the tree to its value cap.
    let mut f = json_call();
    let mut huge = String::from("[");
    while huge.len() < 4 * 1024 * 1024 {
        huge.push_str("{\"a\":1,\"b\":[1,2,3]},");
    }
    huge.push_str("{}]");
    for m in [f.http.as_mut().unwrap(), f.response.as_mut().unwrap()] {
        m.body_preview = Some(huge.clone());
        m.body_len = Some(huge.len() as u64);
        m.headers
            .push(("content-type".into(), "application/json".into()));
    }
    let b = Built::new(&f);
    let w = b.weight();
    assert!(w < 2 * 1024 * 1024, "{w} bytes for one row");
    assert!(
        b.tab_text(DetailTab::Response).contains(&format!(
            "Showing the first 64.0 KB of the {} earwig kept.",
            earwig_core::table::human_bytes(huge.len() as u64)
        )),
        "{}",
        &b.tab_text(DetailTab::Response)[..400]
    );
    match &b.response.body {
        Body::Text(t) => assert!(t.len() <= SHOW_MAX),
        other => panic!("{other:?}"),
    }
    // Deep nesting does not blow up the tree or its text.
    let mut deep = json_call();
    deep.response.as_mut().unwrap().body_preview =
        Some(format!("{}{}", "[".repeat(30_000), "]".repeat(30_000)));
    let b = Built::new(&deep);
    assert!(b.tab_text(DetailTab::Preview).len() < 64 * 1024);

    // The state holds one row, and nothing once released.
    let mut d = FlowDetail::default();
    d.built(&f);
    assert_eq!(d.holds(), Some(f.id));
    assert!(d.weight() > 0);
    // Another row: the first is let go.
    let g = grpc_flow();
    d.built(&g);
    assert_eq!(d.holds(), Some(g.id));
    d.release();
    assert_eq!((d.holds(), d.weight()), (None, 0));
    // The row updated (its response arrived): rebuilt, not kept stale.
    let mut early = json_call();
    early.response = None;
    early.end_ms = None;
    assert!(
        d.built(&early)
            .tab_text(DetailTab::Preview)
            .contains(NO_RESPONSE_YET)
    );
    assert!(
        !d.built(&json_call())
            .tab_text(DetailTab::Preview)
            .contains(NO_RESPONSE_YET)
    );
}

#[test]
fn panes_go_round_and_small_helpers_read_right() {
    let mut t = DetailTab::Headers;
    let mut seen = Vec::new();
    for _ in 0..6 {
        seen.push(t.name());
        t = t.next();
    }
    assert_eq!(
        seen,
        [
            "Headers",
            "Payload",
            "Preview",
            "Response",
            "Timing",
            "This call"
        ]
    );
    assert_eq!(t, DetailTab::Headers);
    assert_eq!(DetailTab::Headers.prev(), DetailTab::Profile);
    assert_eq!(DetailTab::Profile.prev(), DetailTab::Timing);
    assert_eq!(build::status_text(404), "404 Not Found");
    assert_eq!(build::status_text(599), "599");
    assert_eq!(build::percent_decode("a%20b+c%2"), "a b c%2");
    assert_eq!(build::percent_decode("%E2%9C%93%zz"), "✓%zz");
    // Folding: a folded container hides its members.
    let tree = json::parse(r#"{"a":{"b":1,"c":2},"d":3}"#).unwrap();
    assert_eq!(visible(&tree, |_, _| true), [0, 1, 2, 3, 4]);
    assert_eq!(visible(&tree, |i, _| i != 1), [0, 1, 4]);
    assert_eq!(visible(&tree, |_, _| false), [0]);
}

/// A call between two watched processes is one row, the server's; its
/// General section names the caller after the process that served it.
#[test]
fn a_call_between_two_watched_processes_names_its_caller() {
    let mut f = json_call();
    f.pid = Some(4242);
    f.process = Some("uvicorn".into());
    f.peer_pid = Some(4343);
    f.peer_process = Some("python3.13".into());
    let g = Built::new(&f).general;
    let at = |k: &str| g.iter().position(|(n, _)| n == k);
    assert_eq!(
        g[at("Caller").expect("a Caller line")].1,
        "python3.13 (pid 4343), also watched"
    );
    assert_eq!(at("Caller"), at("Process").map(|i| i + 1));
    f.peer_process = None;
    let g = Built::new(&f).general;
    assert!(
        g.iter()
            .any(|(n, v)| n == "Caller" && v == "pid 4343, also watched")
    );
    // An ordinary row has none.
    assert!(
        Built::new(&json_call())
            .general
            .iter()
            .all(|(n, _)| n != "Caller")
    );
}
