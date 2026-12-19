//! A debugpy attach with `connect` connects straight to the program's
//! `debugpy --listen` port (8.0, debug sets): no adapter process, the
//! socket's close is `Disconnected`, a closed port `ConnectFailed`.
use super::*;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

fn attach(port: Option<i64>, adapter: &str) -> LaunchConfig {
    let mut extra = HashMap::new();
    if let Some(port) = port {
        extra.insert(
            "connect".to_string(),
            toml::Value::Table(toml::map::Map::from_iter([(
                "port".to_string(),
                toml::Value::Integer(port),
            )])),
        );
    }
    LaunchConfig {
        name: "app".into(),
        adapter: adapter.into(),
        program: String::new(),
        request: LaunchRequest::Attach,
        args: Vec::new(),
        cwd: None,
        env: HashMap::new(),
        extra,
        adapter_command: None,
        adapter_args: None,
        pre_launch: None,
        extra_env: Vec::new(),
        source: Default::default(),
    }
}

/// Only a debugpy attach with a `connect` port connects directly; the
/// host defaults to 127.0.0.1.
#[test]
fn a_debugpy_attach_with_connect_connects_directly() {
    assert_eq!(
        direct_connect_addr(&attach(Some(5678), "debugpy")).as_deref(),
        Some("127.0.0.1:5678")
    );
    let mut host = attach(Some(9), "debugpy");
    if let Some(toml::Value::Table(t)) = host.extra.get_mut("connect") {
        t.insert("host".into(), toml::Value::String("localhost".into()));
    }
    assert_eq!(direct_connect_addr(&host).as_deref(), Some("localhost:9"));
    assert_eq!(direct_connect_addr(&attach(None, "debugpy")), None);
    assert_eq!(direct_connect_addr(&attach(Some(9), "js-debug")), None);
    let mut launch = attach(Some(9), "debugpy");
    launch.request = LaunchRequest::Launch;
    assert_eq!(direct_connect_addr(&launch), None);
    let mut custom = attach(Some(9), "debugpy");
    custom.adapter_command = Some("python3".into());
    assert_eq!(direct_connect_addr(&custom), None);
}

/// A failed write is kludge having closed the connection (the answer to
/// its `disconnect` can race the close): the peer's next read then sees
/// EOF and says so, where a panic here lost it.
async fn write_msg(w: &mut tokio::net::tcp::OwnedWriteHalf, v: Value) {
    let body = serde_json::to_vec(&v).unwrap();
    let head = format!("Content-Length: {}\r\n\r\n", body.len());
    if w.write_all(head.as_bytes()).await.is_ok() && w.write_all(&body).await.is_ok() {
        let _ = w.flush().await;
    }
}

/// The next event; 60 s catches a hang, it is not the assertion.
fn next(rx: &std_mpsc::Receiver<DapEvent>) -> DapEvent {
    rx.recv_timeout(Duration::from_secs(60)).expect("an event")
}

/// A direct attach talks DAP over the socket (no adapter process):
/// `initialize`, then `attach`; the program closing the socket ends the
/// session with `Disconnected`, the actor's last event.
#[test]
fn a_direct_attach_speaks_dap_and_a_close_is_disconnected() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std_mpsc::channel::<String>();
    rt.spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (r, mut w) = sock.into_split();
        let mut r = tokio::io::BufReader::new(Box::new(r) as server::DapReader);
        for _ in 0..2 {
            let Ok(Some(Message::Request { seq, command, .. })) = server::read_one(&mut r).await
            else {
                return;
            };
            let _ = seen_tx.send(command.clone());
            write_msg(
                &mut w,
                serde_json::json!({"seq": seq, "type": "response", "request_seq": seq,
                    "success": true, "command": command, "body": {}}),
            )
            .await;
            if command == "attach" {
                write_msg(
                    &mut w,
                    serde_json::json!({"seq": 9, "type": "event", "event": "initialized"}),
                )
                .await;
            }
        }
        // The app restarts: the socket closes.
    });
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let (_session, rx) = dap.start(attach(Some(port as i64), "debugpy")).unwrap();
    let mut events = Vec::new();
    loop {
        let ev = next(&rx);
        let done = matches!(ev, DapEvent::Disconnected);
        events.push(format!("{ev:?}"));
        if done {
            break;
        }
    }
    assert_eq!(seen_rx.recv().unwrap(), "initialize");
    assert_eq!(seen_rx.recv().unwrap(), "attach");
    assert!(events.iter().any(|e| e == "Initialized"), "{events:?}");
    assert_eq!(events.last().map(String::as_str), Some("Disconnected"));
}

/// Nothing listening: `ConnectFailed`, then `Terminated`.
#[test]
fn a_closed_port_is_connect_failed_then_terminated() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let (_session, rx) = dap.start(attach(Some(port as i64), "debugpy")).unwrap();
    match next(&rx) {
        DapEvent::ConnectFailed(m) => {
            assert!(
                m.starts_with(&format!("dap: connect 127.0.0.1:{port}: ")),
                "{m}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(next(&rx), DapEvent::Terminated));
    // A sibling is a separate manager: its own session slot.
    let sib = dap.sibling();
    assert!(sib.current().is_none());
    assert!(dap.current().is_some());
}

/// A debug set's attach: debugpy connects to the port directly; node
/// goes through js-debug as a `pwa-node` attach on 127.0.0.1.
#[test]
fn attach_to_port_per_adapter() {
    let c = LaunchConfig::attach_to_port("demo/api".into(), false, 5678, "/r/api".into());
    assert_eq!(
        (c.name.as_str(), c.adapter.as_str()),
        ("demo/api", "debugpy")
    );
    assert_eq!(c.request, LaunchRequest::Attach);
    assert_eq!(c.cwd.as_deref(), Some("/r/api"));
    assert_eq!(direct_connect_addr(&c).as_deref(), Some("127.0.0.1:5678"));
    let args = launch_args(&c);
    assert_eq!(args["request"], "attach");
    assert_eq!(args["connect"]["port"], 5678);
    assert!(args.get("program").is_none(), "{args}");
    // Without it debugpy sends none of the program's output.
    assert_eq!(args["redirectOutput"], true, "{args}");
    let n = LaunchConfig::attach_to_port("demo/web".into(), true, 9229, "/r/web".into());
    assert_eq!(n.adapter, "js-debug");
    assert_eq!(direct_connect_addr(&n), None);
    let args = launch_args(&n);
    assert_eq!(args["type"], "pwa-node");
    assert_eq!(args["port"], 9229);
    assert_eq!(args["address"], "127.0.0.1");
    // js-debug takes `console.*` over the inspector on its own.
    assert!(args.get("redirectOutput").is_none(), "{args}");
}

/// A program listening as `debugpy --listen` does, for the close tests:
/// answers `initialize` / `attach` (then `initialized`), every other
/// request with success, sends `terminated` when told, and never closes
/// its side: it reads until kludge closes the connection, then reports
/// every command it got and `EOF`.
fn holding_peer(
    rt: &tokio::runtime::Runtime,
) -> (
    u16,
    std_mpsc::Receiver<String>,
    tokio::sync::mpsc::UnboundedSender<()>,
) {
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std_mpsc::channel::<String>();
    let (term_tx, mut term_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    rt.spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (r, mut w) = sock.into_split();
        let mut r = tokio::io::BufReader::new(Box::new(r) as server::DapReader);
        loop {
            tokio::select! {
                msg = server::read_one(&mut r) => {
                    let Ok(Some(Message::Request { seq, command, .. })) = msg else {
                        let _ = seen_tx.send("EOF".into());
                        return;
                    };
                    let _ = seen_tx.send(command.clone());
                    write_msg(
                        &mut w,
                        serde_json::json!({"seq": seq, "type": "response", "request_seq": seq,
                            "success": true, "command": command, "body": {}}),
                    )
                    .await;
                    if command == "attach" {
                        write_msg(
                            &mut w,
                            serde_json::json!({"seq": 9, "type": "event", "event": "initialized"}),
                        )
                        .await;
                    }
                }
                Some(()) = term_rx.recv() => {
                    write_msg(
                        &mut w,
                        serde_json::json!({"seq": 10, "type": "event", "event": "terminated"}),
                    )
                    .await;
                }
            }
        }
    });
    (port, seen_rx, term_tx)
}

/// What the peer saw up to the connection's close (`EOF` last); 60 s
/// catches a hang.
fn until_eof(seen: &std_mpsc::Receiver<String>) -> Vec<String> {
    let mut got = Vec::new();
    loop {
        let s = seen
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("the connection never closed; saw {got:?}"));
        let eof = s == "EOF";
        got.push(s);
        if eof {
            return got;
        }
    }
}

fn wait_for(rx: &std_mpsc::Receiver<DapEvent>, want: fn(&DapEvent) -> bool) {
    while !want(&next(rx)) {}
}

/// 8.15 (D1): the editor letting go of an attached session (every handle
/// dropped - a debug set's app ended, its pane or session gone) sends
/// `disconnect` (the program runs on) and closes the socket: the program
/// sees EOF, so debugpy's adapter frees its port. Before, the manager's
/// own copy of the handle kept the actor - and the connection - alive.
#[test]
fn dropping_an_attached_session_disconnects_and_closes_the_socket() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (port, seen, _term) = holding_peer(&rt);
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let (session, rx) = dap.start(attach(Some(port as i64), "debugpy")).unwrap();
    wait_for(&rx, |e| matches!(e, DapEvent::Initialized));
    drop(session);
    let got = until_eof(&seen);
    assert_eq!(&got[got.len() - 2..], ["disconnect", "EOF"], "{got:?}");
    assert!(dap.current().is_none(), "the manager holds no live session");
}

/// The program's `terminated` (its process ended) then the editor's
/// `terminate`: `disconnect` and EOF - nothing of the run keeps the
/// connection, though the editor still holds the handle.
#[test]
fn terminated_then_terminate_closes_the_socket() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (port, seen, term) = holding_peer(&rt);
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let (session, rx) = dap.start(attach(Some(port as i64), "debugpy")).unwrap();
    wait_for(&rx, |e| matches!(e, DapEvent::Initialized));
    term.send(()).unwrap();
    wait_for(&rx, |e| matches!(e, DapEvent::Terminated));
    session.terminate();
    let got = until_eof(&seen);
    assert_eq!(&got[got.len() - 2..], ["disconnect", "EOF"], "{got:?}");
    drop(session);
}

/// 8.21: `connect://host:port` as the adapter connects to an adapter
/// already listening (`lldb-dap --connection listen://...`), whatever the
/// adapter's name; the native events (`process`, `breakpoint`, `module`)
/// arrive; a request to a program that answers nothing (debugpy while
/// lldb holds the process stopped) is `NO_ANSWER` once the session's
/// timeout passed, and the session is still alive for the next one.
#[test]
fn connect_scheme_native_events_and_a_request_timeout() {
    let mut l = attach(None, "lldb-dap");
    l.adapter_command = Some("connect://127.0.0.1:4711".into());
    assert_eq!(direct_connect_addr(&l).as_deref(), Some("127.0.0.1:4711"));

    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    rt.spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (r, mut w) = sock.into_split();
        let mut r = tokio::io::BufReader::new(Box::new(r) as server::DapReader);
        let mut threads_asked = 0;
        while let Ok(Some(Message::Request { seq, command, .. })) = server::read_one(&mut r).await {
            // The first `threads` is never answered: the program is frozen.
            if command == "threads" {
                threads_asked += 1;
                if threads_asked == 1 {
                    continue;
                }
                write_msg(
                    &mut w,
                    serde_json::json!({"seq": seq, "type": "response", "request_seq": seq,
                        "success": true, "command": "threads",
                        "body": {"threads": [{"id": 1, "name": "main"}]}}),
                )
                .await;
                continue;
            }
            write_msg(
                &mut w,
                serde_json::json!({"seq": seq, "type": "response", "request_seq": seq,
                    "success": true, "command": command, "body": {}}),
            )
            .await;
            if command == "attach" {
                for ev in [
                    serde_json::json!({"event": "initialized"}),
                    serde_json::json!({"event": "process",
                        "body": {"name": "python", "systemProcessId": 4242}}),
                    serde_json::json!({"event": "breakpoint", "body": {"reason": "changed",
                        "breakpoint": {"id": 1, "verified": true, "line": 12,
                        "source": {"path": "/c/src/lib.rs"}}}}),
                    serde_json::json!({"event": "module", "body": {"reason": "new",
                        "module": {"id": "1", "name": "nativedemo.so",
                        "path": "/v/nativedemo.so", "symbolStatus": "Symbols not found."}}}),
                ] {
                    let mut ev = ev;
                    ev["seq"] = 50.into();
                    ev["type"] = "event".into();
                    write_msg(&mut w, ev).await;
                }
            }
        }
    });
    let dap = DapManager::new(
        rt.handle().clone(),
        DebugConfig::parse("trace = false").unwrap(),
    );
    let mut l = attach(None, "lldb-dap");
    l.adapter_command = Some(format!("connect://127.0.0.1:{port}"));
    let (session, rx) = dap.start(l).unwrap();
    let (mut pid, mut bp, mut module) = (None, None, None);
    while pid.is_none() || bp.is_none() || module.is_none() {
        match next(&rx) {
            DapEvent::Process { pid: p } => pid = p,
            DapEvent::BreakpointChanged(b) => bp = Some(b),
            DapEvent::Module { name, symbols, .. } => module = Some((name, symbols)),
            _ => {}
        }
    }
    assert_eq!(pid, Some(4242));
    let bp = bp.unwrap();
    assert!(bp.verified && bp.line == 12 && bp.file == std::path::Path::new("/c/src/lib.rs"));
    assert_eq!(module, Some(("nativedemo.so".into(), Some(false))));
    session.set_request_timeout(Some(Duration::from_millis(300)));
    let started = std::time::Instant::now();
    let first = session
        .threads()
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    assert_eq!(first.unwrap_err(), NO_ANSWER);
    assert!(started.elapsed() < Duration::from_secs(10));
    // Not dead: the next request is answered (another handle of the same
    // session shares the timeout).
    let again = dap.current().unwrap();
    again.set_request_timeout(None);
    let second = session
        .threads()
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    assert_eq!(second.unwrap().len(), 1);
}

/// Answer every request on a js-debug-like connection until its
/// `attach` / `launch`; then `initialized` and, with `child`, a
/// `startDebugging` reverse request for one more connection.
async fn answer_until_attached(
    r: &mut tokio::io::BufReader<server::DapReader>,
    w: &mut tokio::net::tcp::OwnedWriteHalf,
    child: bool,
) {
    while let Ok(Some(Message::Request { seq, command, .. })) = server::read_one(r).await {
        write_msg(
            w,
            serde_json::json!({"seq": seq, "type": "response", "request_seq": seq,
                "success": true, "command": command, "body": {}}),
        )
        .await;
        if command == "attach" || command == "launch" {
            write_msg(
                w,
                serde_json::json!({"seq": 800, "type": "event", "event": "initialized"}),
            )
            .await;
            if child {
                write_msg(
                    w,
                    serde_json::json!({"seq": 900, "type": "request", "command": "startDebugging",
                        "arguments": {"request": "attach", "configuration": {}}}),
                )
                .await;
            }
            return;
        }
    }
}

async fn read_to_eof(r: &mut tokio::io::BufReader<server::DapReader>) {
    while let Ok(Some(_)) = server::read_one(r).await {}
}

fn split(
    sock: tokio::net::TcpStream,
) -> (
    tokio::io::BufReader<server::DapReader>,
    tokio::net::tcp::OwnedWriteHalf,
) {
    let (r, w) = sock.into_split();
    (
        tokio::io::BufReader::new(Box::new(r) as server::DapReader),
        w,
    )
}

/// The memory rule: a js-debug child whose connection closed is let go
/// at once - its parked writer and state used to stay for the session's
/// life, one per closed child. B (parked under C) closes and kludge
/// closes its side while the session runs; C closes while active and is
/// let go when the parent's stop parks it.
#[test]
fn a_closed_child_connection_is_let_go_while_the_session_runs() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (seen_tx, seen_rx) = std_mpsc::channel::<&str>();
    rt.spawn(async move {
        let (mut ar, mut aw) = split(listener.accept().await.unwrap().0);
        answer_until_attached(&mut ar, &mut aw, true).await;
        let (mut br, mut bw) = split(listener.accept().await.unwrap().0);
        answer_until_attached(&mut br, &mut bw, true).await;
        let (mut cr, mut cw) = split(listener.accept().await.unwrap().0);
        answer_until_attached(&mut cr, &mut cw, false).await;
        // B is parked under C: it closes, kludge closes its side.
        let _ = bw.shutdown().await;
        read_to_eof(&mut br).await;
        let _ = seen_tx.send("b let go");
        // C, active, closes; the parent's stop parks it - let go too.
        let _ = cw.shutdown().await;
        write_msg(
            &mut aw,
            serde_json::json!({"seq": 801, "type": "event", "event": "stopped",
                "body": {"reason": "breakpoint", "threadId": 1}}),
        )
        .await;
        read_to_eof(&mut cr).await;
        let _ = seen_tx.send("c let go");
    });
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, _event_rx) = std_mpsc::channel();
    let addr_c = addr.clone();
    rt.spawn(async move {
        let io = server::connect_tcp(None, &addr_c).await.unwrap();
        run_actor(
            io,
            attach(None, "js-debug"),
            Some(addr_c),
            cmd_rx,
            event_tx,
            crate::trace::DapTrace::disabled(),
            Arc::new(Gates::default()),
        )
        .await;
    });
    // 60 s catches a hang (the parked writer kept), it is not the assertion.
    let wait = Duration::from_secs(60);
    assert_eq!(seen_rx.recv_timeout(wait), Ok("b let go"));
    assert_eq!(seen_rx.recv_timeout(wait), Ok("c let go"));
    drop(cmd_tx);
}
