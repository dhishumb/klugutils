//! The Git tab's test fixtures never reach a real model: the shared
//! `test_config` gives the in-process echo agent the draft roles.

use super::*;
use crate::ops::testutil::{git, repo};
use review::viewed::mem::MemKv;
use std::net::TcpListener;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn rt() -> tokio::runtime::Handle {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().unwrap())
        .handle()
        .clone()
}

/// `test_config` routes both draft roles to the echo agent.
#[test]
fn test_config_names_the_echo_agent_for_both_draft_roles() {
    let c = crate::test_config();
    for role in ["commit", "pr_comment"] {
        let a = c.agent_with_role(role).expect(role);
        assert_eq!(a.kind, "echo", "{role}");
    }
}

/// Pressing `c` and letting the draft finish never connects to the
/// fallback ollama port. Skipped when 127.0.0.1:11434 is not free.
#[test]
fn the_commit_draft_does_not_touch_the_ollama_port() {
    let Ok(listener) = TcpListener::bind("127.0.0.1:11434") else {
        eprintln!("skipped: 127.0.0.1:11434 is in use");
        return;
    };
    listener.set_nonblocking(true).unwrap();
    let Some(d) = repo("hermetic-commit", 1) else {
        return;
    };
    std::fs::write(d.join("staged.txt"), "x\n").unwrap();
    git(&d, &["add", "staged.txt"]);
    let ctx = SessionCtx::new(d.clone(), "sh".into());
    let mut t = GitTab::new(
        rt(),
        Arc::new(crate::test_config()),
        ctx,
        Arc::new(MemKv::default()),
    );
    t.gh_program = "kludge-test-no-such-gh";
    let end = Instant::now() + Duration::from_secs(60);
    let until = |t: &mut GitTab, done: &dyn Fn(&GitTab) -> bool| {
        while Instant::now() < end {
            t.poll();
            if done(t) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    };
    assert!(until(&mut t, &|t| t.in_flight == 0
        && t.pending_auto_diff.is_none()
        && !t.commits.is_empty()));
    t.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::NONE,
    )));
    assert!(t.body_modal.is_some(), "the commit editor opened");
    assert!(
        until(&mut t, &|t| t.body_draft_rx.is_none()),
        "the draft finished"
    );
    assert!(
        matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "something connected to the ollama port"
    );
}
