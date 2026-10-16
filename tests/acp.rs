//! The ACP client against `issei fake acp`: a real child process, real
//! stdio, the whole turn.

use std::time::Duration;

use issei::work::acp::{AgentEvent, AgentSpec, spawn};
use tokio::sync::mpsc;

fn spec(dir: &std::path::Path, extra: &[&str], auto_approve: bool) -> AgentSpec {
    let mut command = vec![
        env!("CARGO_BIN_EXE_issei").to_string(),
        "fake".into(),
        "acp".into(),
    ];
    command.extend(extra.iter().map(|s| s.to_string()));
    AgentSpec {
        command,
        env: vec!["ISSEI_FAKE_ENV=1".into()],
        cwd: dir.to_path_buf(),
        auto_approve,
    }
}

async fn next(rx: &mut mpsc::UnboundedReceiver<AgentEvent>) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("an event within 10s")
        .expect("channel open")
}

/// Collect until a predicate matches; everything seen, the match last.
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

fn text_of(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_with_permission_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &["--ask"], false), tx);
    assert!(matches!(next(&mut rx).await, AgentEvent::Started { agent } if agent == "fake-acp"));
    h.prompt("Implement PAY-12\nmore");
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Permission { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Thought(t) if t.contains("PAY-12")))
    );
    assert!(seen.iter().any(|e| matches!(e, AgentEvent::ToolCall { kind, status, .. } if kind == "edit" && status == "pending")));
    let AgentEvent::Permission {
        request,
        title,
        diffs,
        options,
    } = seen.last().unwrap()
    else {
        unreachable!()
    };
    assert_eq!(title, "Edit ISSEI_FAKE.txt");
    assert_eq!(diffs.len(), 1);
    let allow = options.iter().find(|o| o.kind == "allow_once").unwrap();
    h.answer(request.clone(), allow.id.clone());
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::FileWritten(p) if p.ends_with("ISSEI_FAKE.txt")))
    );
    assert!(seen.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { status: Some(s), diffs, .. } if s == "completed" && diffs.len() == 1)));
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Plan(p) if p.len() == 2))
    );
    assert!(
        matches!(seen.last().unwrap(), AgentEvent::TurnDone { stop_reason, input_tokens: Some(10), .. } if stop_reason == "end_turn")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ISSEI_FAKE.txt")).unwrap(),
        "written by fake acp\n"
    );
    assert!(text_of(&seen).contains("Done."));
    h.stop();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Exited)).await;
    assert!(!seen.iter().any(|e| matches!(e, AgentEvent::Error(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_edit_fails_the_tool_call() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &["--ask"], false), tx);
    let _ = next(&mut rx).await;
    h.prompt("x");
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Permission { .. })).await;
    let AgentEvent::Permission {
        request, options, ..
    } = seen.last().unwrap()
    else {
        unreachable!()
    };
    let reject = options.iter().find(|o| o.kind == "reject_once").unwrap();
    h.answer(request.clone(), reject.id.clone());
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::ToolUpdate { status: Some(s), .. } if s == "failed"))
    );
    assert!(text_of(&seen).contains("rejected"));
    assert!(!dir.path().join("ISSEI_FAKE.txt").exists());
    h.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_approve_never_asks() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &["--ask"], true), tx);
    let _ = next(&mut rx).await;
    h.prompt("x");
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::Permission { .. }))
    );
    assert!(dir.path().join("ISSEI_FAKE.txt").is_file());
    h.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_lands_mid_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let h = spawn(spec(dir.path(), &["--slow-ms", "8000"], true), tx);
    let _ = next(&mut rx).await;
    h.prompt("x");
    let _ = until(&mut rx, |e| matches!(e, AgentEvent::Text(_))).await;
    let t0 = std::time::Instant::now();
    h.cancel();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        matches!(seen.last().unwrap(), AgentEvent::TurnDone { stop_reason, .. } if stop_reason == "cancelled")
    );
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "cancel took {:?}",
        t0.elapsed()
    );
    assert!(!dir.path().join("ISSEI_FAKE.txt").exists());
    // The session is still usable afterwards, and a second cancel works.
    h.prompt("again");
    let _ = until(&mut rx, |e| matches!(e, AgentEvent::Text(_))).await;
    h.cancel();
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::TurnDone { .. })).await;
    assert!(
        matches!(seen.last().unwrap(), AgentEvent::TurnDone { stop_reason, .. } if stop_reason == "cancelled")
    );
    h.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_agent_is_an_error_not_a_hang() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _h = spawn(
        AgentSpec {
            command: vec!["issei-no-such-agent-binary".into()],
            env: vec![],
            cwd: dir.path().to_path_buf(),
            auto_approve: false,
        },
        tx,
    );
    let seen = until(&mut rx, |e| matches!(e, AgentEvent::Exited)).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Error(m) if m.contains("not on PATH")))
    );
}
