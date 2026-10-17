//! The local-model agent against `issei fake ollama`: a real HTTP
//! server on loopback, the whole turn with a tool call.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::Duration,
};

use issei::work::{
    AgentBackend,
    acp::{AgentEvent, AgentSpec},
    local::{LocalSpec, spawn},
    spawn_agent,
};
use tokio::sync::mpsc;

struct Server {
    child: std::process::Child,
    url: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn server(slow_ms: u64) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_issei"))
        .args([
            "fake",
            "ollama",
            "--port",
            "0",
            "--slow-ms",
            &slow_ms.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("fake server");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit(' ').next().unwrap().to_string();
    Server {
        child,
        url: format!("http://127.0.0.1:{port}"),
    }
}

fn spec(dir: &std::path::Path, url: &str, auto_approve: bool) -> LocalSpec {
    LocalSpec {
        servers: vec![
            ("dead".into(), "http://127.0.0.1:1".into()),
            ("fake".into(), url.to_string()),
        ],
        model: String::new(),
        roots: vec![dir.to_path_buf()],
        auto_approve,
    }
}

async fn next(rx: &mut mpsc::UnboundedReceiver<AgentEvent>) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("an event within 10s")
        .expect("channel open")
}

async fn until(
    rx: &mut mpsc::UnboundedReceiver<AgentEvent>,
    f: impl Fn(&AgentEvent) -> bool,
) -> Vec<AgentEvent> {
    let mut seen = Vec::new();
    loop {
        let e = next(rx).await;
        let done = f(&e);
        seen.push(e);
        if done {
            return seen;
        }
    }
}

#[tokio::test]
async fn a_turn_with_a_tool_call_asks_writes_and_answers() {
    let srv = server(0);
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &srv.url, false), tx);
    match next(&mut rx).await {
        AgentEvent::Started { agent } => assert_eq!(agent, "fake · fake-model"),
        e => panic!("expected Started, got {e:?}"),
    }
    h.prompt("do the thing");
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Permission { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Thought(t) if t.contains("write the file"))),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|e| matches!(e, AgentEvent::ToolCall { title, kind, .. } if title == "write ISSEI_FAKE.txt" && kind == "edit")),
        "{seen:?}"
    );
    let AgentEvent::Permission {
        request,
        title,
        diffs,
        options,
    } = seen.last().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(title, "write ISSEI_FAKE.txt");
    assert_eq!(diffs.len(), 1);
    assert!(diffs[0].old_text.is_none());
    assert_eq!(diffs[0].new_text, "hello from the fake model\n");
    let allow = options.iter().find(|o| o.kind == "allow_once").unwrap();
    assert!(
        !dir.path().join("ISSEI_FAKE.txt").exists(),
        "nothing before the answer"
    );
    h.answer(request.clone(), allow.id.clone());
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::FileWritten(p) if p.ends_with("ISSEI_FAKE.txt")))
    );
    assert!(
        seen.iter().any(
            |e| matches!(e, AgentEvent::ToolUpdate { status: Some(s), .. } if s == "completed")
        )
    );
    let text: String = seen
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "done: wrote ISSEI_FAKE.txt");
    let AgentEvent::TurnDone {
        stop_reason,
        input_tokens,
        output_tokens,
    } = seen.last().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(stop_reason, "end_turn");
    assert_eq!((*input_tokens, *output_tokens), (Some(30), Some(10)));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ISSEI_FAKE.txt")).unwrap(),
        "hello from the fake model\n"
    );
    h.stop();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Exited)).await;
    assert!(matches!(seen.last(), Some(AgentEvent::Exited)));
}

#[tokio::test]
async fn auto_approve_skips_the_question_and_cancel_ends_the_turn() {
    let srv = server(1500);
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &srv.url, true), tx);
    let _ = next(&mut rx).await;
    h.prompt("go");
    // The write happens without a Permission; the final answer stalls.
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Text(_))).await;
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::Permission { .. })),
        "{seen:?}"
    );
    assert!(seen.iter().any(|e| matches!(e, AgentEvent::FileWritten(_))));
    h.cancel();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        matches!(seen.last(), Some(AgentEvent::TurnDone { stop_reason, .. }) if stop_reason == "cancelled"),
        "{seen:?}"
    );
    h.stop();
}

#[tokio::test]
async fn no_server_is_an_error_naming_each_one() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut s = spec(dir.path(), "http://127.0.0.1:2", false);
    s.servers[1].0 = "other".into();
    let _h = spawn(s, tx);
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Exited)).await;
    let err = seen
        .iter()
        .find_map(|e| match e {
            AgentEvent::Error(m) => Some(m.clone()),
            _ => None,
        })
        .expect("an error");
    assert!(
        err.contains("dead: not answering") && err.contains("other: not answering"),
        "{err}"
    );
}

#[tokio::test]
async fn auto_falls_back_to_the_acp_agent_when_no_server_answers() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let backend = AgentBackend::Auto {
        local: spec(dir.path(), "http://127.0.0.1:2", true),
        acp: AgentSpec {
            command: vec![
                env!("CARGO_BIN_EXE_issei").into(),
                "fake".into(),
                "acp".into(),
            ],
            env: Vec::new(),
            cwd: dir.path().to_path_buf(),
            auto_approve: true,
        },
    };
    let h = spawn_agent(backend, tx);
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Started { .. })).await;
    assert!(
        seen.iter().any(|e| matches!(e, AgentEvent::Stderr(m) if m.contains("no local model") && m.contains("fake acp"))),
        "{seen:?}"
    );
    assert!(matches!(seen.last(), Some(AgentEvent::Started { agent }) if agent.contains("fake")));
    h.stop();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Exited)).await;
    assert!(matches!(seen.last(), Some(AgentEvent::Exited)));
}

/// Against the real servers on this machine (aalpaca 11435, then
/// Ollama 11434): `cargo test --test local live -- --ignored`.
#[tokio::test]
#[ignore]
async fn live_local_server_creates_a_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.md"), "# demo\n").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(
        LocalSpec {
            servers: vec![
                ("aalpaca".into(), "http://127.0.0.1:11435".into()),
                ("ollama".into(), "http://127.0.0.1:11434".into()),
            ],
            model: std::env::var("ISSEI_LIVE_MODEL").unwrap_or_default(),
            roots: vec![dir.path().to_path_buf()],
            auto_approve: true,
        },
        tx,
    );
    let started = until(&mut rx, |e| {
        matches!(e, AgentEvent::Started { .. } | AgentEvent::Error(_))
    })
    .await;
    eprintln!("{:?}", started.last());
    h.prompt("Create a file named hello.txt in the working directory containing exactly the line `hi from issei`, then stop. Use the write_file tool.");
    let seen = until(&mut rx, |e| {
        matches!(e, AgentEvent::TurnDone { .. } | AgentEvent::Error(_))
    })
    .await;
    for e in &seen {
        match e {
            AgentEvent::Text(_) | AgentEvent::Thought(_) => {}
            e => eprintln!("{e:?}"),
        }
    }
    h.stop();
    let got = std::fs::read_to_string(dir.path().join("hello.txt")).unwrap_or_default();
    assert!(got.contains("hi from issei"), "got {got:?}");
}
